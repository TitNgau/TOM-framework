//! Public control and data contracts for source-backed, streaming media.
use crate::{Access, Cancel, Error, Result, Session, production_preview::Preview, protocol::field};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use streaming::{Execution, Input, Program, Progress, ProgressSnapshot, StagedOutput};
use tom_core::{
    ObjectRef, Revision,
    original::{OriginalMedia, OriginalSignal},
};
use tom_local::{FileStamp, OriginalBinding, hex_digest};
pub use tom_media::production::pipeline as streaming;
pub use tom_media::production::{
    FfmpegOriginal, FrameIndex, FrameIndexEvidence, OriginalProvider, OriginalRequest, VideoFrame,
};
use tom_media::production::{FrameCacheStats, FrameReader, IndexedSource, source_digest};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProductionPolicy {
    pub max_source_bytes: u64,
    pub max_index_bytes: u64,
    pub max_frame_bytes: u64,
    pub max_audio_read_bytes: u64,
    pub edit_buffer_bytes: u64,
    pub max_edit_buffers: usize,
    pub frame_cache_bytes: u64,
    pub max_readers: usize,
    pub preview_frames: usize,
    pub max_previews: usize,
    pub max_tasks: usize,
    pub max_receipts: usize,
    pub max_deadline_ms: u64,
    pub max_output_bytes: u64,
    pub session_output_bytes: u64,
    pub worker_memory_bytes: u64,
    pub max_inputs_per_worker: usize,
}

impl Default for ProductionPolicy {
    fn default() -> Self {
        Self {
            max_source_bytes: 256 * 1024 * 1024 * 1024,
            max_index_bytes: 64 * 1024 * 1024,
            max_frame_bytes: 128 * 1024 * 1024,
            max_audio_read_bytes: 16 * 1024 * 1024,
            edit_buffer_bytes: 64 * 1024 * 1024,
            max_edit_buffers: 2,
            frame_cache_bytes: 96 * 1024 * 1024,
            max_readers: 4,
            preview_frames: 12,
            max_previews: 2,
            max_tasks: 2,
            max_receipts: 128,
            max_deadline_ms: 24 * 60 * 60 * 1000,
            max_output_bytes: 64 * 1024 * 1024 * 1024,
            session_output_bytes: 96 * 1024 * 1024 * 1024,
            worker_memory_bytes: 4 * 1024 * 1024 * 1024,
            max_inputs_per_worker: 96,
        }
    }
}

impl ProductionPolicy {
    fn validate(self) -> Result<()> {
        if self.max_source_bytes == 0
            || self.max_index_bytes < 1024
            || self.max_frame_bytes == 0
            || self.edit_buffer_bytes == 0
            || self.max_edit_buffers == 0
            || self.max_audio_read_bytes == 0
            || self.max_readers == 0
            || self.preview_frames == 0
            || self.max_previews == 0
            || self.max_tasks == 0
            || self.max_receipts < self.max_tasks
            || self.max_deadline_ms == 0
            || self.max_output_bytes == 0
            || self.session_output_bytes < self.max_output_bytes
            || self.worker_memory_bytes == 0
            || self.max_inputs_per_worker == 0
        {
            return Err(Error::invalid("invalid production media policy"));
        }
        Ok(())
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Ready,
    Committed { object: Option<ObjectRef> },
    Cancelled,
    Failed { code: &'static str, detail: String },
}

pub(super) enum Artifact {
    Original(Box<IndexedSource>, OriginalBinding),
    Rebind(ObjectRef, [u8; 32], OriginalBinding),
    Output(StagedOutput, Vec<OriginalBinding>, Revision),
    FrameScan(FrameScanReceipt),
}

enum State {
    Running,
    Ready(Box<Artifact>),
    Committed(Option<ObjectRef>),
    Cancelled,
    Failed(&'static str, String),
}

impl State {
    fn status(&self) -> JobStatus {
        match self {
            Self::Running => JobStatus::Running,
            Self::Ready(_) => JobStatus::Ready,
            Self::Committed(object) => JobStatus::Committed { object: *object },
            Self::Cancelled => JobStatus::Cancelled,
            Self::Failed(code, detail) => JobStatus::Failed {
                code,
                detail: detail.clone(),
            },
        }
    }

    fn pending(&self) -> bool {
        matches!(self, Self::Running | Self::Ready(_))
    }
}

struct Job {
    hash: [u8; 32],
    cancel: Cancel,
    state: Arc<Mutex<State>>,
    worker: JoinHandle<()>,
    progress: Arc<Progress>,
    reservation: u64,
    started: Instant,
}

struct EditBuffer {
    expected: Revision,
    edits: Vec<tom_core::Edit>,
    bytes: u64,
}

/// A versioned executor for the public typed streaming plan. The SDK pins and
/// authorizes the source descriptors, provides a private destination and owns publication.
pub trait StreamExecutor: Send + Sync + 'static {
    fn definition(&self) -> tom_core::computation::StreamDefinition;
    fn validate(
        &self,
        program: &Program,
        inputs: &[&OriginalMedia],
        policy: ProductionPolicy,
    ) -> Result<()>;
    fn write(
        &self,
        program: &Program,
        inputs: Vec<Input>,
        execution: StreamExecution<'_>,
    ) -> Result<()>;
}

pub struct StreamExecution<'a> {
    pub destination: &'a StagedOutput,
    pub policy: ProductionPolicy,
    pub output_bytes: u64,
    pub cancel: &'a Cancel,
    pub progress: &'a Progress,
}

struct FfmpegExecutor {
    encoder: PathBuf,
    mp3_writer: Option<PathBuf>,
}

impl StreamExecutor for FfmpegExecutor {
    fn definition(&self) -> tom_core::computation::StreamDefinition {
        tom_core::computation::StreamDefinition {
            implementation: "tom.ffmpeg.streaming".into(),
            version: 1,
            configuration_schema: "tom.production.program.1".into(),
        }
    }

    fn validate(
        &self,
        program: &Program,
        inputs: &[&OriginalMedia],
        policy: ProductionPolicy,
    ) -> Result<()> {
        Ok(streaming::check_program(
            program,
            inputs,
            policy.worker_memory_bytes,
        )?)
    }

    fn write(&self, program: &Program, inputs: Vec<Input>, run: StreamExecution<'_>) -> Result<()> {
        Execution {
            encoder: &self.encoder,
            mp3_writer: self.mp3_writer.as_deref(),
            output_bytes: run.output_bytes,
            worker_bytes: run.policy.worker_memory_bytes,
            max_inputs: run.policy.max_inputs_per_worker,
            cancel: run.cancel,
            progress: run.progress,
        }
        .encode(program, inputs, run.destination)?;
        Ok(())
    }
}

pub(crate) struct Production {
    pub(super) policy: ProductionPolicy,
    provider: Arc<dyn OriginalProvider>,
    pub(super) ffmpeg: PathBuf,
    pub(super) executor: Arc<dyn StreamExecutor>,
    reader_worker: Option<PathBuf>,
    jobs: BTreeMap<String, Job>,
    edit_buffers: BTreeMap<String, EditBuffer>,
    readers: BTreeMap<ObjectRef, VerifiedReader>,
    reader_order: VecDeque<ObjectRef>,
    pub(super) previews: BTreeMap<String, Preview>,
}

impl Default for Production {
    fn default() -> Self {
        Self {
            policy: ProductionPolicy::default(),
            provider: Arc::new(FfmpegOriginal::new("ffprobe", "ffprobe-cli-v1")),
            ffmpeg: "ffmpeg".into(),
            executor: Arc::new(FfmpegExecutor {
                encoder: "ffmpeg".into(),
                mp3_writer: None,
            }),
            reader_worker: None,
            jobs: BTreeMap::new(),
            edit_buffers: BTreeMap::new(),
            readers: BTreeMap::new(),
            reader_order: VecDeque::new(),
            previews: BTreeMap::new(),
        }
    }
}

impl Drop for Production {
    fn drop(&mut self) {
        let jobs = std::mem::take(&mut self.jobs);
        for job in jobs.values() {
            job.cancel.cancel();
        }
        for (_, job) in jobs {
            let _ = job.worker.join();
        }
    }
}

/// A source stamp is checked across every read, including cache hits.
pub struct VerifiedReader {
    binding: OriginalBinding,
    stamp_file: File,
    reader: FrameReader,
}

impl VerifiedReader {
    pub fn read(&mut self, frame: u64, cancel: &Cancel) -> Result<VideoFrame> {
        self.binding.verify_open(&self.stamp_file)?;
        let data = self.reader.read(frame, cancel)?;
        self.binding.verify_open(&self.stamp_file)?;
        Ok(data)
    }

    pub fn index(&self) -> &FrameIndex {
        self.reader.index()
    }

    pub fn read_interval(
        &mut self,
        first: u64,
        end: u64,
        cancel: &Cancel,
        mut consume: impl FnMut(u64, VideoFrame) -> Result<()>,
    ) -> Result<()> {
        if first >= end || end > self.index().points.len() as u64 {
            return Err(Error::invalid("visual sequence range"));
        }
        for ordinal in first..end {
            consume(ordinal, self.read(ordinal, cancel)?)?;
        }
        Ok(())
    }
    pub(super) fn make_interactive(&mut self) {
        self.reader.make_interactive();
    }

    pub fn stats(&self) -> FrameCacheStats {
        self.reader.stats()
    }
}

/// A verified source endpoint for the existing continuous processing and device APIs.
pub struct VerifiedWave {
    binding: OriginalBinding,
    file: File,
    endpoint: tom_media::continuous::WaveSource,
}

impl tom_media::continuous::Source for VerifiedWave {
    fn format(&self) -> tom_media::continuous::Format {
        self.endpoint.format()
    }

    fn read(
        &mut self,
        block: &mut tom_media::continuous::Payload,
        control: &tom_media::continuous::Control,
    ) -> tom_media::continuous::Result<Option<tom_media::continuous::Input>> {
        use tom_media::continuous::Fault;
        self.binding
            .verify_open(&self.file)
            .map_err(|error| Fault::Invalid(error.to_string()))?;
        let value = self.endpoint.read(block, control)?;
        self.binding
            .verify_open(&self.file)
            .map_err(|error| Fault::Invalid(error.to_string()))?;
        Ok(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindOriginal {
    pub file: String,
    pub source: OriginalRequest,
    pub deadline_ms: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameScan {
    pub object: ObjectRef,
    pub first: u64,
    pub end: u64,
    pub deadline_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrameScanReceipt {
    pub first: u64,
    pub end: u64,
    pub sha256_rgb24: String,
    pub cache: FrameCacheStats,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamExport {
    pub expected: Revision,
    pub program: Program,
    pub inputs: Vec<ObjectRef>,
    pub file: String,
    pub max_bytes: u64,
    pub deadline_ms: Option<u64>,
}

/// Transfer an adapter-owned temporary file into the host publication protocol.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedOutput {
    pub expected: Revision,
    pub inputs: Vec<ObjectRef>,
    pub temporary: String,
    pub file: String,
    pub max_bytes: u64,
    pub deadline_ms: Option<u64>,
}

impl Production {
    fn add(
        &mut self,
        name: &str,
        fingerprint: [u8; 32],
        deadline: Option<u64>,
        reservation: u64,
        work: impl FnOnce(&Cancel, &Progress) -> Result<Artifact> + Send + 'static,
    ) -> Result<JobStatus> {
        tom_core::computation::identifier(name)?;
        if let Some(job) = self.jobs.get(name) {
            if job.hash != fingerprint {
                return Err(Error::Conflict);
            }
            return Ok(lock(&job.state)?.status());
        }
        let mut active = 0;
        let mut reserved = reservation;
        for job in self.jobs.values() {
            if lock(&job.state)?.pending() {
                active += 1;
                reserved = reserved
                    .checked_add(job.reservation)
                    .ok_or(tom_media::Error::Limit)?;
            }
        }
        if active >= self.policy.max_tasks || reserved > self.policy.session_output_bytes {
            return Err(tom_media::Error::Limit.into());
        }
        if self.jobs.len() >= self.policy.max_receipts {
            let evict = self
                .jobs
                .iter()
                .filter(|(_, job)| {
                    job.worker.is_finished() && job.state.lock().is_ok_and(|s| !s.pending())
                })
                .min_by_key(|(_, job)| job.started)
                .map(|(id, _)| id.clone());
            if let Some(id) = evict {
                if let Some(removed) = self.jobs.remove(&id) {
                    let _ = removed.worker.join();
                }
            } else {
                return Err(tom_media::Error::Limit.into());
            }
        }
        let cancel = match deadline {
            None => Cancel::with_timeout(Duration::from_millis(self.policy.max_deadline_ms))?,
            Some(ms) if (1..=self.policy.max_deadline_ms).contains(&ms) => {
                Cancel::with_timeout(Duration::from_millis(ms))?
            }
            Some(_) => return Err(tom_media::Error::Limit.into()),
        };
        let state = Arc::new(Mutex::new(State::Running));
        let worker_state = state.clone();
        let signal = cancel.clone();
        let progress = Arc::new(Progress::default());
        let worker_progress = progress.clone();
        let worker = thread::Builder::new()
            .name(format!("tom-media-{name}"))
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&signal, &worker_progress)
                }))
                .unwrap_or_else(|_| Err(Error::invalid("media adapter panicked")));
                if let Ok(mut state) = worker_state.lock() {
                    *state = match signal.check() {
                        Err(tom_media::Error::Cancelled) => State::Cancelled,
                        Err(error) => State::Failed("timeout", error.to_string()),
                        Ok(()) => match result {
                            Ok(value) => State::Ready(Box::new(value)),
                            Err(error) if error.code() == "cancelled" => State::Cancelled,
                            Err(error) => State::Failed(error.code(), error.to_string()),
                        },
                    };
                }
            })?;
        self.jobs.insert(
            name.into(),
            Job {
                hash: fingerprint,
                cancel,
                state,
                worker,
                progress,
                reservation,
                started: Instant::now(),
            },
        );
        Ok(JobStatus::Running)
    }

    fn close_reader(&mut self, key: ObjectRef) -> bool {
        self.reader_order.retain(|other| *other != key);
        self.readers.remove(&key).is_some()
    }

    fn job(&self, name: &str) -> Result<&Job> {
        self.jobs
            .get(name)
            .ok_or_else(|| Error::invalid("production task"))
    }
}

fn lock(state: &Mutex<State>) -> Result<std::sync::MutexGuard<'_, State>> {
    state
        .lock()
        .map_err(|_| Error::invalid("production task lock"))
}

impl Session {
    pub fn configure_production(
        &mut self,
        policy: ProductionPolicy,
        provider: Arc<dyn OriginalProvider>,
        ffmpeg: PathBuf,
        reader_worker: Option<PathBuf>,
    ) -> Result<()> {
        policy.validate()?;
        if !self.production.jobs.is_empty() || !self.production.readers.is_empty() {
            return Err(Error::invalid(
                "configure before creating production jobs or readers",
            ));
        }
        StagedOutput::recover(&self.outputs, &self.project.issuer().to_string())?;
        self.production.policy = policy;
        self.production.provider = provider;
        self.production.executor = Arc::new(FfmpegExecutor {
            encoder: ffmpeg.clone(),
            mp3_writer: None,
        });
        self.production.ffmpeg = ffmpeg;
        self.production.reader_worker = reader_worker;
        Ok(())
    }

    pub fn configure_mp3_writer(&mut self, path: PathBuf) -> Result<()> {
        let encoder = self.production.ffmpeg.clone();
        self.set_stream_executor(Arc::new(FfmpegExecutor {
            encoder,
            mp3_writer: Some(path),
        }))
    }

    pub fn set_stream_executor(&mut self, executor: Arc<dyn StreamExecutor>) -> Result<()> {
        if !self.production.jobs.is_empty() {
            return Err(Error::Conflict);
        }
        let definition = executor.definition();
        tom_core::computation::identifier(&definition.implementation)?;
        tom_core::computation::identifier(&definition.configuration_schema)?;
        if definition.version == 0 {
            return Err(Error::ContractMismatch);
        }
        self.production.executor = executor;
        Ok(())
    }

    pub fn start_original(
        &mut self,
        access: Access,
        name: &str,
        request: BindOriginal,
    ) -> Result<JobStatus> {
        access.require(Access::Full)?;
        let fingerprint = Sha256::digest(serde_json::to_vec(&("bind-v1", &request))?).into();
        let path = super::session::read_path(&self.resources, &request.file)?;
        let key = self.project.new_object_ref()?;
        let provider = self.production.provider.clone();
        let policy = self.production.policy;
        self.production.add(
            name,
            fingerprint,
            request.deadline_ms,
            0,
            move |cancel, _| {
                let file = File::open(&path)?;
                let stamp = FileStamp::read(&file.metadata()?)?;
                let binding = OriginalBinding { path, stamp };
                let source = provider.inspect(
                    &file,
                    key,
                    request.source,
                    policy.max_index_bytes,
                    policy.max_source_bytes,
                    cancel,
                )?;
                binding.verify_open(&file)?;
                if source.object.key != key
                    || source.object.evidence.provider != provider.id()
                    || source.object.source_bytes != stamp.bytes
                    || source.index.len() as u64 > policy.max_index_bytes
                {
                    return Err(Error::ContractMismatch);
                }
                Ok(Artifact::Original(Box::new(source), binding))
            },
        )
    }

    pub fn start_original_rebind(
        &mut self,
        access: Access,
        request: &str,
        key: ObjectRef,
        relative: &str,
        deadline_ms: Option<u64>,
    ) -> Result<JobStatus> {
        access.require(Access::Full)?;
        let path = super::session::read_path(&self.resources, relative)?;
        let (source, _) = self.project.original(&key)?;
        let expected = source.evidence.container_sha256;
        let budget = self.production.policy.max_source_bytes;
        let fingerprint = Sha256::digest(serde_json::to_vec(&(
            "rebind-v1",
            key,
            relative,
            deadline_ms,
        ))?)
        .into();
        self.production
            .add(request, fingerprint, deadline_ms, 0, move |cancel, _| {
                let file = File::open(&path)?;
                let binding = OriginalBinding {
                    path,
                    stamp: FileStamp::read(&file.metadata()?)?,
                };
                let (sha, _) = source_digest(&file, budget, cancel)?;
                binding.verify_open(&file)?;
                if expected != sha {
                    return Err(tom_media::Error::Replaced.into());
                }
                Ok(Artifact::Rebind(key, sha, binding))
            })
    }

    pub fn start_frame_scan(
        &mut self,
        access: Access,
        name: &str,
        scan: FrameScan,
    ) -> Result<JobStatus> {
        access.require(Access::Read)?;
        let mut reader = self.open_original_video(access, scan.object)?;
        let fingerprint = Sha256::digest(serde_json::to_vec(&("frame-scan-v1", &scan))?).into();
        self.production.add(
            name,
            fingerprint,
            scan.deadline_ms,
            0,
            move |cancel, progress| {
                let mut hash = Sha256::new();
                let mut snapshot = ProgressSnapshot {
                    frames: 0,
                    micros: 0,
                    bytes: 0,
                };
                reader.read_interval(scan.first, scan.end, cancel, |_, frame| {
                    hash.update(&**frame.rgb24);
                    snapshot.frames += 1;
                    snapshot.bytes = snapshot.bytes.saturating_add(frame.rgb24.len() as u64);
                    progress.report(snapshot);
                    Ok(())
                })?;
                Ok(Artifact::FrameScan(FrameScanReceipt {
                    first: scan.first,
                    end: scan.end,
                    sha256_rgb24: format!("{:x}", hash.finalize()),
                    cache: reader.stats(),
                }))
            },
        )
    }

    pub fn frame_scan_receipt(&self, access: Access, name: &str) -> Result<FrameScanReceipt> {
        access.require(Access::Read)?;
        let state = lock(&self.production.job(name)?.state)?;
        if let State::Ready(artifact) = &*state
            && let Artifact::FrameScan(receipt) = artifact.as_ref()
        {
            return Ok(receipt.clone());
        }
        Err(Error::invalid("frame scan is not ready"))
    }

    pub fn production_progress(&self, access: Access, name: &str) -> Result<ProgressSnapshot> {
        access.require(Access::Query)?;
        Ok(self.production.job(name)?.progress.snapshot())
    }

    pub fn start_stream_export(
        &mut self,
        access: Access,
        name: &str,
        request: StreamExport,
    ) -> Result<JobStatus> {
        access.require(Access::Full)?;
        if request.max_bytes == 0 || request.max_bytes > self.production.policy.max_output_bytes {
            return Err(tom_media::Error::Limit.into());
        }
        let definition = self.production.executor.definition();
        let fingerprint =
            Sha256::digest(serde_json::to_vec(&("stream-v1", definition, &request))?).into();
        if let Some(job) = self.production.jobs.get(name) {
            if job.hash != fingerprint {
                return Err(Error::Conflict);
            }
            return Ok(lock(&job.state)?.status());
        }
        if let Some(published) =
            crate::production_receipt::published(&self.project, &self.outputs, name)?
        {
            if published != fingerprint {
                return Err(Error::Conflict);
            }
            return Ok(JobStatus::Committed { object: None });
        }
        if request.expected != self.project.query().revision() {
            return Err(Error::Conflict);
        }
        let target = super::session::output_path(&self.outputs, &request.file)?;
        if target.exists() {
            return Err(Error::invalid("output already exists"));
        }
        let outputs = self.outputs.clone();
        let namespace = self.project.issuer().to_string();
        let policy = self.production.policy;
        let executor = self.production.executor.clone();
        let mut program = request.program;
        let mut sources = Vec::new();
        let mut pin = |slot: &mut usize| -> Result<()> {
            let key = *request
                .inputs
                .get(*slot)
                .ok_or_else(|| Error::invalid("stream input slot"))?;
            let (media, binding) = self.project.original(&key)?;
            Self::check_resource(&self.resources, binding)?;
            *slot = sources.len();
            sources.push((media.clone(), binding.clone()));
            Ok(())
        };
        match &mut program {
            Program::Audio(plan) => {
                for clip in &mut plan.clips {
                    pin(&mut clip.input)?;
                }
            }
            Program::AudioFile(plan) => pin(&mut plan.input)?,
            Program::Video(plan) => {
                for layer in &mut plan.layers {
                    pin(&mut layer.input)?;
                }
                if let Some(audio) = &mut plan.audio {
                    pin(&mut audio.input)?;
                }
            }
            Program::Adapter(plan) => {
                for selected in &mut plan.uses {
                    pin(&mut selected.input)?;
                }
            }
        }
        if sources.is_empty() || sources.len() > policy.max_inputs_per_worker {
            return Err(tom_media::Error::Limit.into());
        }
        self.production.add(
            name,
            fingerprint,
            request.deadline_ms,
            request.max_bytes,
            move |cancel, progress| {
                let mut files = Vec::with_capacity(sources.len());
                let mut bindings = Vec::with_capacity(sources.len());
                let mut pinned = Vec::with_capacity(sources.len());
                for (media, binding) in sources {
                    cancel.check()?;
                    let file = binding.open()?;
                    pinned.push(file.try_clone()?);
                    files.push(Input { media, file });
                    bindings.push(binding);
                }
                let staged = StagedOutput::create(&outputs, &namespace, target)?;
                let metadata = files.iter().map(|input| &input.media).collect::<Vec<_>>();
                executor.validate(&program, &metadata, policy)?;
                let runtime = cancel.child();
                thread::scope(|scope| {
                    let (finished, heartbeat) = mpsc::channel::<()>();
                    let checked_bindings = &bindings;
                    let checked_files = &pinned;
                    let checked_runtime = &runtime;
                    let watch = scope.spawn(move || -> Result<()> {
                        while heartbeat.recv_timeout(Duration::from_millis(200))
                            == Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            checked_runtime.check()?;
                            for (binding, file) in checked_bindings.iter().zip(checked_files) {
                                if binding.verify_open(file).is_err() {
                                    checked_runtime.cancel();
                                    return Err(tom_media::Error::Replaced.into());
                                }
                            }
                        }
                        Ok(())
                    });
                    let result = executor.write(
                        &program,
                        files,
                        StreamExecution {
                            destination: &staged,
                            policy,
                            output_bytes: request.max_bytes,
                            cancel: &runtime,
                            progress,
                        },
                    );
                    drop(finished);
                    watch
                        .join()
                        .map_err(|_| Error::invalid("source monitoring failed"))??;
                    result
                })?;
                cancel.check()?;
                let encoded = staged.file.symlink_metadata()?;
                if !encoded.is_file() || encoded.len() == 0 || encoded.len() > request.max_bytes {
                    return Err(tom_media::Error::Limit.into());
                }
                File::open(&staged.file)?.sync_all()?;
                for (binding, file) in bindings.iter().zip(&pinned) {
                    binding.verify_open(file)?;
                }
                Ok(Artifact::Output(staged, bindings, request.expected))
            },
        )
    }

    /// Adopt a completed file from a project-owned stage on the output filesystem.
    /// The adapter closes all writers and retains responsibility for its temporary link.
    pub fn adopt_prepared_output(
        &mut self,
        access: Access,
        name: &str,
        request: PreparedOutput,
    ) -> Result<JobStatus> {
        use std::{fs, os::unix::fs::MetadataExt};
        access.require(Access::Full)?;
        if request.max_bytes == 0 || request.max_bytes > self.production.policy.max_output_bytes {
            return Err(tom_media::Error::Limit.into());
        }
        let fingerprint =
            Sha256::digest(serde_json::to_vec(&("prepared-output-v1", &request))?).into();
        if let Some(job) = self.production.jobs.get(name) {
            if job.hash != fingerprint {
                return Err(Error::Conflict);
            }
            return Ok(lock(&job.state)?.status());
        }
        if let Some(published) =
            crate::production_receipt::published(&self.project, &self.outputs, name)?
        {
            if published != fingerprint {
                return Err(Error::Conflict);
            }
            return Ok(JobStatus::Committed { object: None });
        }
        if request.expected != self.project.query().revision() {
            return Err(Error::Conflict);
        }
        let target = crate::session::output_path(&self.outputs, &request.file)?;
        let temporary = crate::session::output_path(&self.outputs, &request.temporary)?;
        let namespace = self.project.issuer().to_string();
        if !StagedOutput::owns_stage_path(&self.outputs, &namespace, &temporary)
            || target.exists()
            || !temporary.symlink_metadata()?.is_file()
        {
            return Err(Error::invalid("prepared output path"));
        }
        let mut bindings = request
            .inputs
            .iter()
            .map(|key| -> Result<_> {
                let (_, binding) = self.project.original(key)?;
                Self::check_resource(&self.resources, binding)?;
                Ok(binding.clone())
            })
            .collect::<Result<Vec<_>>>()?;
        let outputs = self.outputs.clone();
        self.production.add(
            name,
            fingerprint,
            request.deadline_ms,
            request.max_bytes,
            move |cancel, progress| {
                for binding in &bindings {
                    cancel.check()?;
                    binding.open()?;
                }
                let original = temporary.symlink_metadata()?;
                if !original.is_file() || original.len() == 0 || original.len() > request.max_bytes
                {
                    return Err(tom_media::Error::Limit.into());
                }
                let staged = StagedOutput::create(&outputs, &namespace, target)?;
                fs::hard_link(&temporary, &staged.file)?;
                let received = staged.file.symlink_metadata()?;
                if !received.is_file()
                    || (
                        received.dev(),
                        received.ino(),
                        received.len(),
                        received.mtime(),
                        received.mtime_nsec(),
                    ) != (
                        original.dev(),
                        original.ino(),
                        original.len(),
                        original.mtime(),
                        original.mtime_nsec(),
                    )
                {
                    return Err(tom_media::Error::Replaced.into());
                }
                let file = File::open(&staged.file)?;
                file.sync_all()?;
                bindings.push(OriginalBinding {
                    path: staged.file.clone(),
                    stamp: FileStamp::read(&file.metadata()?)?,
                });
                cancel.check()?;
                progress.report(ProgressSnapshot {
                    frames: 0,
                    micros: 0,
                    bytes: received.len(),
                });
                Ok(Artifact::Output(staged, bindings, request.expected))
            },
        )
    }

    pub fn production_status(&self, access: Access, request: &str) -> Result<JobStatus> {
        access.require(Access::Query)?;
        if self.production.jobs.contains_key(request) {
            return Ok(lock(&self.production.job(request)?.state)?.status());
        }
        if crate::production_receipt::published(&self.project, &self.outputs, request)?.is_some() {
            return Ok(JobStatus::Committed { object: None });
        }
        Err(Error::invalid("production task"))
    }

    pub fn cancel_production(&self, access: Access, request: &str) -> Result<JobStatus> {
        access.require(Access::Full)?;
        let job = self.production.job(request)?;
        let mut state = lock(&job.state)?;
        if let State::Ready(artifact) = &*state
            && let Artifact::Output(staged, _, _) = artifact.as_ref()
            && staged.is_linked()?
        {
            staged.publish(&job.cancel)?;
            *state = State::Committed(None);
            return Ok(state.status());
        }
        if state.pending() {
            job.cancel.cancel();
        }
        if matches!(*state, State::Ready(_)) {
            *state = State::Cancelled;
        }
        Ok(state.status())
    }

    pub fn commit_production(
        &mut self,
        access: Access,
        name: &str,
        expected: Revision,
    ) -> Result<JobStatus> {
        access.require(Access::Full)?;
        if !self.production.jobs.contains_key(name)
            && crate::production_receipt::published(&self.project, &self.outputs, name)?.is_some()
        {
            return Ok(JobStatus::Committed { object: None });
        }
        let job = self.production.job(name)?;
        let mut state = lock(&job.state)?;
        if matches!(*state, State::Committed(_)) {
            return Ok(state.status());
        }
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        let State::Ready(artifact) = &*state else {
            return Err(Error::invalid("production task is not ready"));
        };
        let key = match artifact.as_ref() {
            Artifact::Original(source, binding) => {
                self.project.register_original(
                    expected,
                    source.object.clone(),
                    binding.clone(),
                    &source.index,
                )?;
                Some(source.object.key)
            }
            Artifact::Rebind(key, sha, binding) => {
                self.project.rebind_original(key, *sha, binding.clone())?;
                Some(*key)
            }
            Artifact::FrameScan(_) => None,
            Artifact::Output(staged, bindings, started) => {
                if *started != expected {
                    return Err(Error::Conflict);
                }
                for binding in bindings {
                    if binding.path == staged.file && staged.is_linked()? {
                        if crate::production_receipt::published(&self.project, &self.outputs, name)?
                            != Some(job.hash)
                        {
                            return Err(tom_media::Error::Replaced.into());
                        }
                    } else {
                        binding.open()?;
                    }
                }
                crate::production_receipt::write(
                    &self.project,
                    &self.outputs,
                    name,
                    job.hash,
                    staged,
                    self.production.policy.max_receipts,
                )?;
                staged.publish(&job.cancel)?;
                None
            }
        };
        *state = State::Committed(key);
        drop(state);
        if let Some(key) = key {
            self.production.close_reader(key);
        }
        Ok(JobStatus::Committed { object: key })
    }

    pub fn original_media(&self, access: Access, key: ObjectRef) -> Result<&OriginalMedia> {
        access.require(Access::Query)?;
        Ok(self.project.original(&key)?.0)
    }

    /// Check that the original is still accessible with its verified file identity.
    pub fn verify_original(&self, access: Access, key: ObjectRef) -> Result<&OriginalMedia> {
        access.require(Access::Read)?;
        let (media, binding) = self.project.original(&key)?;
        Self::check_resource(&self.resources, binding)?;
        binding.open()?;
        Ok(media)
    }

    pub fn open_original_wave(&self, access: Access, key: ObjectRef) -> Result<VerifiedWave> {
        access.require(Access::Read)?;
        let (media, binding) = self.project.original(&key)?;
        let OriginalSignal::Audio(audio) = media.signal else {
            return Err(Error::invalid("expected Audio"));
        };
        if media.evidence.container != "wav"
            || media.evidence.stream.channel_count != Some(1)
            || !matches!(
                audio.format.sample,
                tom_core::media::SampleFormat::S16Le | tom_core::media::SampleFormat::F32Le
            )
        {
            return Err(
                tom_media::Error::Unsupported("continuous WAVE requires mono S16 or F32").into(),
            );
        }
        Self::check_resource(&self.resources, binding)?;
        let file = binding.open()?;
        let endpoint = tom_media::continuous::WaveSource::from_file(file.try_clone()?)
            .map_err(|error| Error::invalid(error.to_string()))?;
        if endpoint.remaining() != audio.frames {
            return Err(Error::ContractMismatch);
        }
        Ok(VerifiedWave {
            binding: binding.clone(),
            file,
            endpoint,
        })
    }

    pub fn read_original_audio(
        &self,
        access: Access,
        key: ObjectRef,
        start: u64,
        end: u64,
        cancel: &Cancel,
    ) -> Result<Vec<u8>> {
        access.require(Access::Read)?;
        let (object, binding) = self.project.original(&key)?;
        Self::check_resource(&self.resources, binding)?;
        let file = binding.open()?;
        let bytes = tom_media::production::read_audio_range(
            &self.production.ffmpeg,
            &file,
            object,
            start,
            end,
            self.production.policy.max_audio_read_bytes,
            cancel,
        )?;
        binding.verify_open(&file)?;
        Ok(bytes)
    }

    pub(super) fn check_resource(root: &std::path::Path, binding: &OriginalBinding) -> Result<()> {
        let path = binding.path.strip_prefix(root).map_err(|_| Error::Denied)?;
        let authorized = super::session::read_path(root, path.to_str().ok_or(Error::Denied)?)?;
        if authorized != binding.path {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub fn open_original_video(&self, access: Access, key: ObjectRef) -> Result<VerifiedReader> {
        access.require(Access::Read)?;
        let (object, binding) = self.project.original(&key)?;
        let OriginalSignal::Visual(visual) = &object.signal else {
            return Err(Error::invalid("expected Visual source"));
        };
        let worker = self
            .production
            .reader_worker
            .as_ref()
            .ok_or_else(|| Error::invalid("no native frame reader is installed"))?;
        Self::check_resource(&self.resources, binding)?;
        let file = binding.open()?;
        let index = self
            .project
            .read_original_index(visual.index_sha256, self.production.policy.max_index_bytes)?;
        let index: FrameIndex = serde_json::from_slice(&index)?;
        let reader = FrameReader::open(
            worker,
            file,
            object.evidence.stream.stream,
            visual,
            index,
            self.production.policy.max_frame_bytes,
            self.production.policy.frame_cache_bytes,
        )?;
        Ok(VerifiedReader {
            binding: binding.clone(),
            stamp_file: binding.open()?,
            reader,
        })
    }

    fn cached_reader(&mut self, access: Access, key: ObjectRef) -> Result<&mut VerifiedReader> {
        access.require(Access::Read)?;
        if !self.production.readers.contains_key(&key) {
            if self.production.readers.len() >= self.production.policy.max_readers {
                let Some(eldest) = self.production.reader_order.front().copied() else {
                    return Err(tom_media::Error::Limit.into());
                };
                self.production.close_reader(eldest);
            }
            let reader = self.open_original_video(access, key)?;
            self.production.readers.insert(key, reader);
        }
        self.production.reader_order.retain(|other| *other != key);
        self.production.reader_order.push_back(key);
        self.production
            .readers
            .get_mut(&key)
            .ok_or_else(|| Error::invalid("frame reader"))
    }

    pub fn read_original_frame(
        &mut self,
        access: Access,
        key: ObjectRef,
        frame: u64,
        cancel: &Cancel,
    ) -> Result<(VideoFrame, FrameCacheStats)> {
        let reader = self.cached_reader(access, key)?;
        let result = reader
            .read(frame, cancel)
            .map(|output| (output, reader.stats()));
        if result.is_err() {
            self.production.close_reader(key);
        }
        result
    }

    pub(crate) fn production_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
        cancel: &Cancel,
    ) -> Result<Value> {
        use super::session::{output_path, revision, val};
        let task = || field(req, "request");
        match op {
            "production_discover" => Ok(
                json!({"contract": "tom.production/1", "policy":self.production.policy,
                "provider":self.production.provider.id(), "executor":self.production.executor.definition(),
                "frame_reader": self.production.reader_worker.is_some()}),
            ),
            "production_bind" => Ok(json!(self.start_original(
                access,
                task()?,
                val(req, "spec")?
            )?)),
            "production_rebind" => Ok(json!(self.start_original_rebind(
                access,
                task()?,
                val(req, "key")?,
                field(req, "file")?,
                req.get("deadline_ms").and_then(Value::as_u64)
            )?)),
            "production_frame_scan" => Ok(json!(self.start_frame_scan(
                access,
                task()?,
                val(req, "spec")?
            )?)),
            "production_frame_scan_result" => Ok(json!(self.frame_scan_receipt(access, task()?)?)),
            "production_export" => Ok(json!(self.start_stream_export(
                access,
                task()?,
                val(req, "spec")?
            )?)),
            "production_adopt_output" => Ok(json!(self.adopt_prepared_output(
                access,
                task()?,
                val(req, "spec")?
            )?)),
            "production_progress" => Ok(json!(self.production_progress(access, task()?)?)),
            "production_task" => Ok(json!(self.production_status(access, task()?)?)),
            "production_cancel" => Ok(json!(self.cancel_production(access, task()?)?)),
            "production_commit" => Ok(json!(self.commit_production(
                access,
                task()?,
                revision(req)?
            )?)),
            "production_edit_open" => {
                access.require(Access::Full)?;
                let name = task()?;
                tom_core::computation::identifier(name)?;
                let expected = revision(req)?;
                if expected != self.project.query().revision()
                    || self.production.edit_buffers.contains_key(name)
                {
                    return Err(Error::Conflict);
                }
                if self.production.edit_buffers.len() == self.production.policy.max_edit_buffers {
                    return Err(tom_media::Error::Limit.into());
                }
                self.production.edit_buffers.insert(
                    name.into(),
                    EditBuffer {
                        expected,
                        edits: Vec::new(),
                        bytes: 0,
                    },
                );
                Ok(json!({"revision":expected}))
            }
            "production_edit_page" => {
                access.require(Access::Full)?;
                cancel.check()?;
                let buffer = self
                    .production
                    .edit_buffers
                    .get_mut(task()?)
                    .ok_or_else(|| Error::invalid("edit buffer"))?;
                if buffer.expected != self.project.query().revision() {
                    return Err(Error::Conflict);
                }
                let mut edits: Vec<tom_core::Edit> = val(req, "edits")?;
                super::session::validate_public_edits(&mut edits)?;
                let bytes = serde_json::to_vec(&edits)?.len() as u64;
                let bytes = buffer
                    .bytes
                    .checked_add(bytes)
                    .filter(|size| *size <= self.production.policy.edit_buffer_bytes)
                    .ok_or(tom_core::Error::ResourceLimit)?;
                buffer.edits.extend(edits);
                buffer.bytes = bytes;
                Ok(json!({"edits":buffer.edits.len(),"bytes":bytes}))
            }
            "production_edit_discard" => {
                access.require(Access::Full)?;
                Ok(json!({"discarded":self.production.edit_buffers.remove(task()?).is_some()}))
            }
            "production_edit_apply" => {
                access.require(Access::Full)?;
                let name = task()?;
                let expected = revision(req)?;
                let buffer = self
                    .production
                    .edit_buffers
                    .get(name)
                    .ok_or_else(|| Error::invalid("edit buffer"))?;
                if expected != buffer.expected || expected != self.project.query().revision() {
                    return Err(Error::Conflict);
                }
                let buffer = self.production.edit_buffers.remove(name).unwrap();
                let check = || cancel.check().map_err(|_| tom_core::Error::Cancelled);
                let revision = self.project.commit_checked(expected, buffer.edits, check)?;
                Ok(json!({"revision":revision}))
            }
            "production_register_text" => {
                use std::io::Read;
                access.require(Access::Full)?;
                let expected = revision(req)?;
                if expected != self.project.query().revision() {
                    return Err(Error::Conflict);
                }
                let path = super::session::read_path(&self.resources, field(req, "file")?)?;
                let file = File::open(path)?;
                let mut bytes = Vec::new();
                file.take(tom_core::MAX_TEXT_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() > tom_core::MAX_TEXT_BYTES {
                    return Err(tom_core::Error::ResourceLimit.into());
                }
                let key = self.project.new_object_ref()?;
                let content = String::from_utf8(bytes)
                    .map_err(|_| Error::invalid("text requires valid UTF-8"))?;
                let text = tom_core::TextVersion::new(key, content, val(req, "origin")?)?;
                let scalars = text.scalar_count();
                cancel.check()?;
                let committed = self.project.commit(
                    expected,
                    [tom_core::Edit::RegisterObject(
                        tom_core::ObjectVersion::Text(text),
                    )],
                )?;
                Ok(json!({"revision":committed,"object":key,"scalars":scalars}))
            }
            "production_original" => Ok(json!(self.original_media(access, val(req, "key")?)?)),
            "production_check_original" => {
                Ok(json!(self.verify_original(access, val(req, "key")?)?))
            }
            "production_audio_range" => {
                if req.get("file").is_some() {
                    access.require(Access::Full)?;
                }
                let bytes = self.read_original_audio(
                    access,
                    val(req, "key")?,
                    crate::protocol::u64str(&req["start"])?,
                    crate::protocol::u64str(&req["end"])?,
                    cancel,
                )?;
                if let Some(relative) = req.get("file").and_then(Value::as_str) {
                    write_read_output(&output_path(&self.outputs, relative)?, &bytes)?;
                }
                Ok(json!({"bytes":bytes.len(),"sha256":hex_digest(&Sha256::digest(&bytes).into())}))
            }
            "production_time_frame" => {
                let key = val(req, "key")?;
                let reader = self.cached_reader(access, key)?;
                reader.binding.verify_open(&reader.stamp_file)?;
                let ordinal = reader.index().at(val(req, "at")?)?;
                Ok(json!({"frame":ordinal}))
            }
            "production_frame" => {
                if req.get("file").is_some() {
                    access.require(Access::Full)?;
                }
                let (frame, stats) = self.read_original_frame(
                    access,
                    val(req, "key")?,
                    crate::protocol::u64str(&req["frame"])?,
                    cancel,
                )?;
                if let Some(relative) = req.get("file").and_then(Value::as_str) {
                    write_read_output(&output_path(&self.outputs, relative)?, &frame.rgb24)?;
                }
                Ok(
                    json!({"width":frame.width,"height":frame.height,"pts":frame.pts.to_string(),
                    "interval":frame.interval.map(crate::protocol::range_json),
                    "sha256":frame.rgb24.sha256(),"cache":stats}),
                )
            }
            "production_close_reader" => {
                access.require(Access::Read)?;
                let key: ObjectRef = val(req, "key")?;
                Ok(json!({"closed":self.production.close_reader(key)}))
            }
            _ if op.starts_with("production_preview_") => {
                self.production_preview_call(access, op, req)
            }
            _ => self.production_program_call(access, op, req),
        }
    }
}

fn write_read_output(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let mut output = OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(error) = output.write_all(bytes) {
        drop(output);
        let _ = std::fs::remove_file(path);
        return Err(error.into());
    }
    Ok(())
}
