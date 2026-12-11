use super::*;
use crate::general::{
    AudioBackend, AudioBackendInfo, AudioBackendJob, AudioRequest, AudioSelection, BackendPlan,
    Budget, FfmpegProvider, ImportRequest, MediaCommit, MediaObject, MediaOrigin, MediaPolicy,
    MediaProvider, MkvExport, ProviderInfo, Signal, SourceInfo, TaskState, TaskStatus,
    VisualComposition, WavExport,
};
use crate::general::{
    MediaReadLease, VisualBackend, VisualBackendInfo, VisualBackendJob, VisualBackendKey,
    lease::file_digest, policy::check_bytes,
};
use std::{
    io::{ErrorKind, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};
use tom_core::ObjectId;
use tom_media::general::{AudioExecution, AudioInput, validate_audio};

const MAX_JOBS: usize = 4;
const MAX_RECORDS: usize = 64;

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Scratch {
    fn create(base: &Path) -> Result<Self> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::invalid("temporary media identity"))?;
        let path = base.join(format!("pending-{:032x}", u128::from_be_bytes(nonce)));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
    fn content(&self) -> PathBuf {
        self.0.join("content")
    }

    fn retain_content(&self) -> Result<()> {
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            if entry.file_name() == "content" {
                continue;
            }
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

struct Sink {
    file: File,
    sha: Sha256,
    bytes: u64,
    max: u64,
    reserved: u64,
    exceeded: Option<u64>,
}
impl Sink {
    fn create(path: &Path, limit: u64) -> Result<Self> {
        Ok(Self {
            file: OpenOptions::new()
                .create_new(true)
                .write(true)
                .read(true)
                .open(path)?,
            sha: Sha256::new(),
            bytes: 0,
            max: limit,
            reserved: 0,
            exceeded: None,
        })
    }
    fn reserve_provider_scratch(&mut self, bytes: u64) -> Result<()> {
        check_bytes("task temporary disk", bytes, self.max)?;
        self.reserved = bytes;
        Ok(())
    }

    fn check_budget(&self) -> Result<()> {
        if let Some(requested) = self.exceeded {
            check_bytes("task temporary disk", requested, self.max)?;
        }
        Ok(())
    }

    fn complete(mut self, signal: &Signal, cancel: &Cancel) -> Result<[u8; 32]> {
        if self.bytes != signal.byte_len()? {
            return Err(tom_media::Error::Replaced.into());
        }
        if let Signal::Audio(format) = signal {
            self.file.seek(SeekFrom::Start(0))?;
            validate_audio(&mut self.file, *format, cancel)?;
        }
        self.file.sync_all()?;
        let mut permissions = self.file.metadata()?.permissions();
        permissions.set_readonly(true);
        self.file.set_permissions(permissions)?;
        Ok(self.sha.finalize().into())
    }
}
impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let used = self.reserved + self.bytes;
        if data.len() as u64 > self.max - used {
            self.exceeded = Some(used.saturating_add(data.len() as u64));
            return Err(ErrorKind::FileTooLarge.into());
        }
        let n = self.file.write(data)?;
        self.sha.update(&data[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

struct Ready {
    staging: Scratch,
    object: MediaObject,
    sources: Option<SourceInfo>,
}

enum State {
    Running,
    Ready(Box<Ready>),
    Failed(&'static str, String),
    Cancelled,
    Committed,
}
impl State {
    fn active(&self) -> bool {
        matches!(self, Self::Running | Self::Ready(_))
    }
}

struct Job {
    fingerprint: [u8; 32],
    temporary_bytes: u64,
    cancel: Cancel,
    progress: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
    handle: JoinHandle<()>,
}
impl Job {
    fn status(&self, object: ObjectRef) -> Result<TaskStatus> {
        let mut value = TaskStatus {
            object,
            state: TaskState::Running,
            completed: self.progress.load(Ordering::Relaxed),
            code: None,
            detail: None,
            sources: None,
        };
        match &*self
            .state
            .lock()
            .map_err(|_| Error::invalid("worker state"))?
        {
            State::Running => {}
            State::Ready(item) => {
                value.state = TaskState::Ready;
                value.sources = item.sources.clone();
            }
            State::Failed(code, message) => {
                value.state = TaskState::Failed;
                value.code = Some(code);
                value.detail = Some(message.clone());
            }
            State::Cancelled => value.state = TaskState::Cancelled,
            State::Committed => value.state = TaskState::Committed,
        }
        Ok(value)
    }
}

pub(super) struct Tasks {
    policy: MediaPolicy,
    providers: BTreeMap<String, Arc<dyn MediaProvider>>,
    audio_backends: BTreeMap<(String, String), Arc<dyn AudioBackend>>,
    visual_backends: BTreeMap<(String, String), Arc<dyn VisualBackend>>,
    jobs: BTreeMap<ObjectRef, Job>,
}
impl Tasks {
    pub(super) fn new(policy: MediaPolicy) -> Self {
        let provider = FfmpegProvider::default();
        let id = provider.info().id;
        Self {
            policy,
            providers: BTreeMap::from([(id, Arc::new(provider) as Arc<dyn MediaProvider>)]),
            audio_backends: BTreeMap::new(),
            visual_backends: BTreeMap::new(),
            jobs: BTreeMap::new(),
        }
    }
}
impl Drop for Tasks {
    fn drop(&mut self) {
        for job in self.jobs.values() {
            job.cancel.cancel();
        }
        for (_, job) in std::mem::take(&mut self.jobs) {
            let _ = job.handle.join();
        }
    }
}

type Production = (Signal, MediaOrigin, Option<SourceInfo>);
type Work = dyn FnOnce(&Path, &mut Sink, &Cancel, &AtomicU64) -> Result<Production> + Send;

impl Tasks {
    fn active_resources(&self) -> Result<(usize, u64)> {
        let mut count = 0;
        let mut bytes = 0u64;
        for job in self.jobs.values() {
            if job
                .state
                .lock()
                .map_err(|_| Error::invalid("worker state"))?
                .active()
            {
                count += 1;
                bytes = bytes
                    .checked_add(job.temporary_bytes)
                    .ok_or(tom_media::Error::Limit)?;
            }
        }
        Ok((count, bytes))
    }

    fn start(
        &mut self,
        base: &Path,
        key: ObjectRef,
        fingerprint: [u8; 32],
        budget: Budget,
        work: Box<Work>,
    ) -> Result<TaskStatus> {
        self.policy.check_task(budget)?;
        if let Some(previous) = self.jobs.get(&key) {
            if previous.fingerprint != fingerprint {
                return Err(Error::Conflict);
            }
            let status = previous.status(key)?;
            if !matches!(status.state, TaskState::Cancelled | TaskState::Failed) {
                return Ok(status);
            }
            if !previous.handle.is_finished() {
                return Ok(status);
            }
            self.jobs.remove(&key);
        }
        let (active, reserved) = self.active_resources()?;
        let remaining = self.policy.max_session_temporary_bytes - reserved;
        check_bytes(
            "host available session temporary disk",
            budget.temporary_bytes,
            remaining,
        )?;
        if active >= MAX_JOBS {
            return Err(tom_media::Error::Limit.into());
        }
        if self.jobs.len() >= MAX_RECORDS {
            let removed = self
                .jobs
                .iter()
                .find(|(_, j)| j.handle.is_finished() && j.state.lock().is_ok_and(|s| !s.active()))
                .map(|(&key, _)| key);
            if let Some(key) = removed {
                self.jobs.remove(&key);
            } else {
                return Err(tom_media::Error::Limit.into());
            }
        }
        let staging = Scratch::create(base)?;
        let cancel = match budget.deadline_ms {
            Some(ms) => Cancel::with_timeout(Duration::from_millis(ms.into()))?,
            None => Cancel::default(),
        };
        let progress = Arc::new(AtomicU64::new(0));
        let state = Arc::new(Mutex::new(State::Running));
        let worker_cancel = cancel.clone();
        let worker_progress = progress.clone();
        let worker_state = state.clone();
        let handle = thread::Builder::new()
            .name("tom-media-worker".into())
            .spawn(move || {
                let execute = || -> Result<Ready> {
                    let mut sink = Sink::create(&staging.content(), budget.temporary_bytes)?;
                    let result = work(&staging.0, &mut sink, &worker_cancel, &worker_progress);
                    sink.check_budget()?;
                    let (signal, origin, sources) = result?;
                    let sha256 = sink.complete(&signal, &worker_cancel)?;
                    staging.retain_content()?;
                    Ok(Ready {
                        staging,
                        object: MediaObject {
                            key,
                            signal,
                            sha256,
                            origin,
                            request_sha256: fingerprint,
                        },
                        sources,
                    })
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(execute));
                if let Ok(mut state) = worker_state.lock() {
                    *state = match (worker_cancel.check(), result) {
                        (Err(tom_media::Error::Cancelled), _) => State::Cancelled,
                        (Err(error), _) => {
                            let error = Error::Media(error);
                            State::Failed(error.code(), error.to_string())
                        }
                        (Ok(()), Ok(Ok(ready))) => State::Ready(Box::new(ready)),
                        (Ok(()), Ok(Err(Error::Media(tom_media::Error::Unsupported(reason))))) => {
                            State::Failed("unsupported", reason.into())
                        }
                        (Ok(()), Ok(Err(error))) => State::Failed(error.code(), error.to_string()),
                        (Ok(()), Err(_)) => {
                            State::Failed("failed", "media worker terminated unexpectedly".into())
                        }
                    };
                }
            })?;
        let job = Job {
            fingerprint,
            temporary_bytes: budget.temporary_bytes,
            cancel,
            progress,
            state,
            handle,
        };
        let status = job.status(key)?;
        self.jobs.insert(key, job);
        Ok(status)
    }
}

impl Session {
    pub fn media_policy(&self) -> MediaPolicy {
        self.general.policy
    }

    pub(super) fn native_binding_byte_limit(&self) -> Result<u64> {
        let (_, reserved) = self.general.active_resources()?;
        let policy = self.media_policy();
        Ok(policy
            .max_task_temporary_bytes
            .min(policy.max_session_temporary_bytes - reserved))
    }

    pub(super) fn check_canonical_budget<'a>(
        &self,
        additions: impl IntoIterator<Item = &'a MediaObject>,
    ) -> Result<()> {
        let limit = self.media_policy().max_project_canonical_bytes;
        if limit != u64::MAX {
            let mut additions = additions.into_iter().peekable();
            if additions.peek().is_some() {
                check_bytes(
                    "project canonical media",
                    self.project.canonical_media_bytes_after(additions)?,
                    limit,
                )?;
            }
        }
        Ok(())
    }

    pub fn add_media_provider(&mut self, provider: Arc<dyn MediaProvider>) -> Result<()> {
        let info = provider.info();
        if !token(&info.id)
            || info.interpretation_version.is_empty()
            || self.general.providers.len() >= 32
        {
            return Err(Error::invalid("provider identity or catalog limit"));
        }
        if self.general.providers.contains_key(&info.id) {
            return Err(Error::Conflict);
        }
        self.general.providers.insert(info.id, provider);
        Ok(())
    }

    pub fn media_providers(&self) -> Vec<ProviderInfo> {
        self.general.providers.values().map(|p| p.info()).collect()
    }

    fn task_key(&self, request: &str) -> Result<ObjectRef> {
        if !token(request) || request.len() > 96 {
            return Err(Error::invalid("request identity"));
        }
        let hash = Sha256::digest(format!("tom.general.media.v1/{request}"));
        Ok(ObjectId::new(
            self.project.issuer(),
            u128::from_be_bytes(hash[..16].try_into().unwrap()),
        )?
        .at(1)?)
    }

    fn retained_job(
        &self,
        key: ObjectRef,
        fingerprint: Option<[u8; 32]>,
    ) -> Result<Option<TaskStatus>> {
        let query = self.project.query();
        let Some(ObjectVersion::Media(value)) = query.retained_object(&key) else {
            return Ok(None);
        };
        if fingerprint.is_some_and(|fp| value.request_sha256 != fp) {
            return Err(Error::Conflict);
        }
        let state = if query.object(&key).is_some() {
            TaskState::Committed
        } else {
            TaskState::Retained
        };
        Ok(Some(TaskStatus {
            object: key,
            state,
            completed: 0,
            code: None,
            detail: None,
            sources: None,
        }))
    }

    pub fn start_media_import(
        &mut self,
        access: Access,
        request: &str,
        spec: ImportRequest,
    ) -> Result<TaskStatus> {
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        let fp = Sha256::digest(serde_json::to_vec(&("import", &spec))?).into();
        if let Some(done) = self.retained_job(key, Some(fp))? {
            return Ok(done);
        }
        let provider = self
            .general
            .providers
            .get(&spec.provider)
            .cloned()
            .ok_or_else(|| Error::invalid("provider is not installed in this host"))?;
        let path = read_path(&self.resources, &spec.file)?;
        self.general.start(
            &self.project.media_storage()?,
            key,
            fp,
            spec.budget,
            Box::new(move |directory, sink, cancel, progress| {
                let (signal, evidence, info) = decode_source(
                    provider.as_ref(),
                    &spec,
                    &path,
                    directory,
                    sink,
                    cancel,
                    progress,
                )?;
                Ok((signal, MediaOrigin::Source(evidence), Some(info)))
            }),
        )
    }

    pub(super) fn prepare_native_binding(
        &self,
        key: ObjectRef,
        request_sha: [u8; 32],
        spec: ImportRequest,
        cancel: &Cancel,
    ) -> Result<NativeBinding> {
        self.media_policy().check_task(spec.budget)?;
        let staging = Scratch::create(&self.project.media_storage()?)?;
        let provider = self
            .general
            .providers
            .get(&spec.provider)
            .ok_or_else(|| Error::invalid("provider is not installed in this host"))?;
        let path = read_path(&self.resources, &spec.file)?;
        let mut sink = Sink::create(&staging.content(), spec.budget.temporary_bytes)?;
        let (signal, source, _) = decode_source(
            provider.as_ref(),
            &spec,
            &path,
            &staging.0,
            &mut sink,
            cancel,
            &AtomicU64::new(0),
        )?;
        let sha256 = sink.complete(&signal, cancel)?;
        staging.retain_content()?;
        Ok(NativeBinding {
            staging,
            object: MediaObject {
                key,
                signal,
                sha256,
                origin: MediaOrigin::Source(source),
                request_sha256: request_sha,
            },
        })
    }

    pub fn start_audio_computation(
        &mut self,
        access: Access,
        request: &str,
        plan: AudioRequest,
    ) -> Result<TaskStatus> {
        self.start_audio_plan(access, request, plan, None)
    }

    pub(crate) fn start_audio_plan(
        &mut self,
        access: Access,
        request: &str,
        plan: AudioRequest,
        authority: Option<(
            tom_core::computation::ComputationRef,
            tom_core::computation::ComputationRef,
        )>,
    ) -> Result<TaskStatus> {
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        let fp = Sha256::digest(serde_json::to_vec(&("audio", &plan, authority))?).into();
        if let Some(done) = self.retained_job(key, Some(fp))? {
            return Ok(done);
        }
        self.media_policy().check_task(plan.budget)?;
        let _ = plan.operation.layout(plan.inputs.len())?;
        let items = self.pin_audio_inputs(&plan.inputs)?;
        self.general.start(
            &self.project.media_storage()?,
            key,
            fp,
            plan.budget,
            Box::new(move |_, sink, cancel, progress| {
                let inputs = load_pinned_audio(items, cancel)?;
                let exec = AudioExecution {
                    operation: plan.operation,
                    output: plan.output,
                    block_frames: plan.budget.block_frames as usize,
                    memory_bytes: plan.budget.working_bytes,
                    cancel,
                };
                let signal =
                    exec.run(inputs, sink, |end| progress.store(end, Ordering::Relaxed))?;
                Ok((
                    Signal::Audio(signal),
                    MediaOrigin::Computed {
                        implementation: audio_id(plan.operation).into(),
                        input_ranges: plan
                            .inputs
                            .iter()
                            .map(|input| {
                                Some(tom_core::ContentRange::AudioSamples {
                                    start: input.start,
                                    end: input.end,
                                })
                            })
                            .collect(),
                        parameters: audio_parameters(&plan),
                        inputs: plan.inputs.iter().map(|i| i.object).collect(),
                        usage: authority.map(|value| value.0),
                        configuration: authority.map(|value| value.1),
                        request_sha256: fp,
                    },
                    None,
                ))
            }),
        )
    }

    pub(crate) fn start_audio_graph(
        &mut self,
        request: &str,
        plan: crate::general::audio_graph::AudioGraph,
    ) -> Result<TaskStatus> {
        use tom_core::computation::Parameter::{Flag, Integer};
        let key = self.task_key(request)?;
        let fp = Sha256::digest(serde_json::to_vec(&("audio-graph", &plan))?).into();
        if let Some(done) = self.retained_job(key, Some(fp))? {
            return Ok(done);
        }
        let selections = plan.inputs.values().cloned().collect::<Vec<_>>();
        let inputs = self.pin_audio_inputs(&selections)?;
        self.general.start(
            &self.project.media_storage()?,
            key,
            fp,
            plan.budget,
            Box::new(move |directory, sink, cancel, progress| {
                let mut pinned = BTreeMap::new();
                for (name, (file, sha, signal, range)) in plan.inputs.keys().cloned().zip(inputs) {
                    if file_digest(&file, signal.byte_len()?, cancel)? != sha {
                        return Err(tom_media::Error::Replaced.into());
                    }
                    pinned.insert(name, (file, signal, range));
                }
                let result = plan.run(directory, pinned, sink, cancel, |n| {
                    progress.store(n, Ordering::Relaxed)
                })?;
                let integer = |n: u64| {
                    i64::try_from(n)
                        .map(Integer)
                        .map_err(|_| tom_media::Error::Limit)
                };
                Ok((
                    Signal::Audio(result.signal),
                    MediaOrigin::Computed {
                        implementation: "tom.audio.graph/1".into(),
                        inputs: selections.iter().map(|source| source.object).collect(),
                        input_ranges: selections
                            .iter()
                            .map(|s| {
                                Some(tom_core::ContentRange::AudioSamples {
                                    start: s.start,
                                    end: s.end,
                                })
                            })
                            .collect(),
                        parameters: BTreeMap::from([
                            ("latency".into(), integer(result.extent.latency)?),
                            ("tail".into(), integer(result.extent.tail)?),
                            ("temporary_bytes".into(), integer(result.scratch_bytes)?),
                            ("nodes".into(), Integer(result.nodes.into())),
                            (
                                "exact".into(),
                                Flag(plan.rounding == crate::general::Rounding::Exact),
                            ),
                            (
                                "saturate".into(),
                                Flag(plan.clipping == crate::general::Clipping::Saturate),
                            ),
                        ]),
                        usage: Some(plan.usage),
                        configuration: Some(plan.configuration),
                        request_sha256: fp,
                    },
                    None,
                ))
            }),
        )
    }

    pub fn add_audio_backend(&mut self, backend: Arc<dyn AudioBackend>) -> Result<()> {
        let info = backend.info();
        tom_core::computation::identifier(&info.id)?;
        tom_core::computation::identifier(&info.version)?;
        if info.id.starts_with("tom.") || self.general.audio_backends.len() >= 32 {
            return Err(Error::invalid(
                "native audio backend identity or catalog limit",
            ));
        }
        let key = (info.id, info.version);
        if self.general.audio_backends.contains_key(&key) {
            return Err(Error::Conflict);
        }
        self.general.audio_backends.insert(key, backend);
        Ok(())
    }

    pub(crate) fn external_audio_backend(
        &self,
        id: &str,
        version: &str,
    ) -> Option<Arc<dyn AudioBackend>> {
        self.general
            .audio_backends
            .get(&(id.to_owned(), version.to_owned()))
            .cloned()
    }

    pub fn audio_backends(&self) -> Vec<AudioBackendInfo> {
        self.general
            .audio_backends
            .values()
            .map(|backend| backend.info())
            .collect()
    }

    pub(crate) fn start_audio_backend(
        &mut self,
        request: &str,
        backend: Arc<dyn AudioBackend>,
        plan: BackendPlan,
    ) -> Result<TaskStatus> {
        let key = self.task_key(request)?;
        let fp = Sha256::digest(serde_json::to_vec(&("kernel", &plan))?).into();
        if let Some(done) = self.retained_job(key, Some(fp))? {
            return Ok(done);
        }
        let items = self.pin_audio_inputs(&plan.inputs)?;
        self.general.start(
            &self.project.media_storage()?,
            key,
            fp,
            plan.budget,
            Box::new(move |_, sink, cancel, progress| {
                let inputs = load_pinned_audio(items, cancel)?;
                let audio = backend.run(AudioBackendJob {
                    inputs,
                    format: plan.format,
                    rounding: plan.rounding,
                    clipping: plan.clipping,
                    parameters: &plan.parameters,
                    budget: plan.budget,
                    cancel,
                    output: sink,
                    progress: &mut |n| progress.store(n, Ordering::Relaxed),
                })?;
                if audio.format != plan.format {
                    return Err(Error::ContractMismatch);
                }
                Ok((
                    Signal::Audio(audio),
                    MediaOrigin::Computed {
                        implementation: format!("{}/{}", plan.kernel.id, plan.kernel.version),
                        inputs: plan.inputs.iter().map(|i| i.object).collect(),
                        input_ranges: plan
                            .inputs
                            .iter()
                            .map(|i| {
                                Some(tom_core::ContentRange::AudioSamples {
                                    start: i.start,
                                    end: i.end,
                                })
                            })
                            .collect(),
                        usage: Some(plan.authority.0),
                        configuration: Some(plan.authority.1),
                        parameters: plan.parameters,
                        request_sha256: fp,
                    },
                    None,
                ))
            }),
        )
    }

    fn pin_audio_inputs(&self, inputs: &[AudioSelection]) -> Result<Vec<PinnedAudio>> {
        let revision = self.project.query();
        let mut items = Vec::with_capacity(inputs.len());
        for input in inputs {
            let Some(ObjectVersion::Media(value)) = revision.object(&input.object) else {
                return Err(Error::invalid("audio inputs must be verified native media"));
            };
            let Signal::Audio(signal) = value.signal else {
                return Err(Error::invalid("Audio input"));
            };
            if input.start >= input.end || input.end > signal.frames {
                return Err(tom_core::Error::IncompatibleRange.into());
            }
            items.push((
                File::open(self.project.canonical_media_path(&input.object)?)?,
                value.sha256,
                signal,
                input.start..input.end,
            ));
        }
        Ok(items)
    }

    pub fn add_visual_backend(&mut self, backend: Arc<dyn VisualBackend>) -> Result<()> {
        let capability = backend.info();
        tom_core::computation::identifier(&capability.id)?;
        tom_core::computation::identifier(&capability.version)?;
        if capability.id.starts_with("tom.")
            || capability.sampling.is_empty()
            || self.general.visual_backends.len() >= 32
        {
            return Err(Error::invalid("Visual backend identity or catalog limit"));
        }
        let key = (capability.id, capability.version);
        if self.general.visual_backends.contains_key(&key) {
            return Err(Error::Conflict);
        }
        self.general.visual_backends.insert(key, backend);
        Ok(())
    }

    pub fn visual_backends(&self) -> Vec<VisualBackendInfo> {
        std::iter::once(VisualBackendInfo {
            id: "tom.visual.composite".into(),
            version: "1".into(),
            sampling: vec![crate::general::Sampling::Nearest],
            rotation: crate::general::RotationSupport::RightAngles,
        })
        .chain(
            self.general
                .visual_backends
                .values()
                .map(|value| value.info()),
        )
        .collect()
    }

    pub fn start_visual_composition(
        &mut self,
        access: Access,
        request: &str,
        plan: VisualComposition,
    ) -> Result<TaskStatus> {
        self.start_visual_composition_with_backend(access, request, plan, None)
    }

    pub fn start_visual_composition_with_backend(
        &mut self,
        access: Access,
        request: &str,
        plan: VisualComposition,
        backend: Option<VisualBackendKey>,
    ) -> Result<TaskStatus> {
        use tom_media::general::{CompositionExecution, VisualInput};
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        let render = if let Some(key) = backend {
            Some(
                self.general
                    .visual_backends
                    .get(&(key.id, key.version))
                    .cloned()
                    .ok_or_else(|| Error::invalid("Visual backend is not installed"))?,
            )
        } else {
            None
        };
        let capability = render.as_ref().map(|backend| backend.info());
        let fp = Sha256::digest(match &capability {
            Some(info) => serde_json::to_vec(&("compose-backend", &plan, info))?,
            None => serde_json::to_vec(&("compose", &plan))?,
        })
        .into();
        if let Some(done) = self.retained_job(key, Some(fp))? {
            return Ok(done);
        }
        self.media_policy().check_task(plan.budget)?;
        let format = plan.canvas.signal()?;
        check_bytes(
            "task temporary disk",
            format.byte_len()?,
            plan.budget.temporary_bytes,
        )?;
        if plan.layers.is_empty() || plan.layers.len() > 128 {
            return Err(tom_media::Error::Limit.into());
        }
        let mut items = Vec::with_capacity(plan.layers.len());
        for layer in &plan.layers {
            let angle = layer.transform.rotation_degrees()?;
            if let Some(info) = &capability
                && (!info.sampling.contains(&layer.transform.sampling)
                    || !info.rotation.accepts(angle))
            {
                return Err(
                    tom_media::Error::Unsupported("Visual backend transform selection").into(),
                );
            }
            let media = self.media_object(access, &layer.object)?;
            let Signal::Visual(format) = media.signal else {
                return Err(Error::invalid("layer requires native Visual"));
            };
            items.push((
                layer.clone(),
                File::open(self.project.canonical_media_path(&layer.object)?)?,
                media.sha256,
                format,
            ));
        }
        self.general.start(
            &self.project.media_storage()?,
            key,
            fp,
            plan.budget,
            Box::new(move |_, sink, cancel, progress| {
                let mut verified = std::collections::BTreeSet::new();
                let mut inputs = Vec::new();
                for (layer, mut file, sha, format) in items {
                    if verified.insert(layer.object)
                        && file_digest(&file, format.byte_len()?, cancel)? != sha
                    {
                        return Err(tom_media::Error::Replaced.into());
                    }
                    file.seek(SeekFrom::Start(0))?;
                    inputs.push(VisualInput {
                        format,
                        data: Box::new(file),
                        timing: layer.timing,
                        transform: layer.transform,
                    });
                }
                let result = if let Some(renderer) = render {
                    let output = renderer.run(VisualBackendJob {
                        canvas: plan.canvas,
                        inputs,
                        budget: plan.budget,
                        cancel,
                        output: sink,
                        progress: &mut |n| progress.store(n, Ordering::Relaxed),
                    })?;
                    if output != format {
                        return Err(Error::ContractMismatch);
                    }
                    output
                } else {
                    CompositionExecution {
                        canvas: plan.canvas,
                        memory_bytes: plan.budget.working_bytes,
                        cancel,
                    }
                    .run(inputs, sink, |n| progress.store(n, Ordering::Relaxed))?
                };
                Ok((
                    Signal::Visual(result),
                    MediaOrigin::Computed {
                        implementation: capability.map_or_else(
                            || "tom.visual.composite/1".into(),
                            |info| format!("{}/{}", info.id, info.version),
                        ),
                        input_ranges: vec![],
                        parameters: BTreeMap::from([
                            (
                                "frame_rate".into(),
                                tom_core::computation::Parameter::Rational(Time::new(
                                    plan.canvas.rate.numerator.into(),
                                    plan.canvas.rate.denominator.into(),
                                )?),
                            ),
                            (
                                "layer_count".into(),
                                tom_core::computation::Parameter::Integer(plan.layers.len() as i64),
                            ),
                        ]),
                        inputs: plan.layers.iter().map(|l| l.object).collect(),
                        usage: None,
                        configuration: None,
                        request_sha256: fp,
                    },
                    None,
                ))
            }),
        )
    }

    /// Blocking file export for a native Rust caller or an offline CLI process.
    pub fn export_mkv(&self, access: Access, command: MkvExport, cancel: &Cancel) -> Result<u64> {
        use tom_media::general::MkvSources;
        access.require(Access::Full)?;
        self.media_policy().check_export(command.max_bytes)?;
        let visual = self.media_object(Access::Read, &command.visual)?;
        let Signal::Visual(format) = visual.signal else {
            return Err(Error::invalid("MKV Visual input"));
        };
        let path = self.media_read_path(Access::Read, &command.visual)?;
        if file_digest(&File::open(&path)?, format.byte_len()?, cancel)? != visual.sha256 {
            return Err(tom_media::Error::Replaced.into());
        }
        let audio = command
            .audio
            .map(|key| {
                let audio = self.media_object(Access::Read, &key)?;
                let Signal::Audio(signal) = audio.signal else {
                    return Err(Error::invalid("MKV Audio input"));
                };
                let resource = self.media_read_path(Access::Read, &key)?;
                if file_digest(&File::open(&resource)?, signal.byte_len()?, cancel)? != audio.sha256
                {
                    return Err(tom_media::Error::Replaced.into());
                }
                Ok((resource, signal))
            })
            .transpose()?;
        let mux = MkvSources {
            visual: &path,
            signal: &format,
            rate: command.rate,
            audio: audio
                .as_ref()
                .map(|(file, signal)| (file.as_path(), *signal)),
        };
        Ok(mux.export(
            &output_path(&self.outputs, &command.file)?,
            command.max_bytes,
            cancel,
        )?)
    }

    /// Blocking WAVE export. The caller must explicitly supply speaker order.
    pub fn export_wav(&self, access: Access, command: WavExport, cancel: &Cancel) -> Result<u64> {
        access.require(Access::Full)?;
        let roles = command.layout.roles();
        self.media_policy().check_export(command.max_bytes)?;
        if command.audio.len() != roles.len() {
            return Err(tom_media::Error::Limit.into());
        }
        let mut format = None;
        let mut paths = Vec::with_capacity(roles.len());
        for (key, role) in command.audio.iter().zip(roles) {
            let media = self.media_object(Access::Read, key)?;
            let Signal::Audio(audio) = media.signal else {
                return Err(Error::invalid("WAVE Audio input"));
            };
            if format
                .replace(audio)
                .is_some_and(|recorded| recorded != audio)
            {
                return Err(Error::invalid(
                    "WAVE signals require matching format and extent",
                ));
            }
            if let MediaOrigin::Source(source) = &media.origin
                && source.role.as_deref().is_some_and(|known| known != *role)
            {
                return Err(Error::invalid(
                    "WAVE explicit speaker order conflicts with source role",
                ));
            }
            let path = self.media_read_path(Access::Read, key)?;
            if file_digest(&File::open(&path)?, audio.byte_len()?, cancel)? != media.sha256 {
                return Err(tom_media::Error::Replaced.into());
            }
            paths.push(path);
        }
        let paths = paths.iter().map(PathBuf::as_path).collect::<Vec<_>>();
        Ok(tom_media::general::export_wave(
            &paths,
            format.unwrap(),
            command.layout,
            &output_path(&self.outputs, &command.file)?,
            command.max_bytes,
            cancel,
        )?)
    }

    /// Verify a native media resource once and return a bounded reader in ordinal coordinates.
    pub fn open_media_range(
        &self,
        access: Access,
        key: &ObjectRef,
        range: std::ops::Range<u64>,
        cancel: &Cancel,
    ) -> Result<std::io::Take<File>> {
        self.open_media_lease(access, key, cancel)?
            .into_range(range, cancel)
    }

    pub fn open_media_lease(
        &self,
        access: Access,
        key: &ObjectRef,
        cancel: &Cancel,
    ) -> Result<MediaReadLease> {
        access.require(Access::Read)?;
        let media = self.media_object(access, key)?;
        let (count, width) = match &media.signal {
            Signal::Audio(spec) => (spec.frames, spec.format.sample.bytes() as u64),
            Signal::Visual(spec) => (spec.frame_count(), spec.frame_bytes()?),
        };
        MediaReadLease::open(
            File::open(self.media_read_path(access, key)?)?,
            count,
            width,
            media.sha256,
            cancel,
        )
    }

    pub fn media_task(&self, access: Access, request: &str) -> Result<TaskStatus> {
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        if let Some(done) = self.retained_job(key, None)? {
            return Ok(done);
        }
        self.general
            .jobs
            .get(&key)
            .ok_or_else(|| Error::invalid("unknown media task"))?
            .status(key)
    }

    pub fn cancel_media_task(&self, access: Access, request: &str) -> Result<TaskStatus> {
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        if let Some(done) = self.retained_job(key, None)? {
            return Ok(done);
        }
        let job = self
            .general
            .jobs
            .get(&key)
            .ok_or_else(|| Error::invalid("unknown media task"))?;
        let mut state = job
            .state
            .lock()
            .map_err(|_| Error::invalid("worker state"))?;
        if state.active() {
            job.cancel.cancel();
            if matches!(*state, State::Ready(_)) {
                *state = State::Cancelled;
            }
        }
        drop(state);
        job.status(key)
    }

    pub fn commit_media_task(
        &mut self,
        access: Access,
        request: &str,
        expected: Revision,
    ) -> Result<MediaCommit> {
        access.require(Access::Full)?;
        let key = self.task_key(request)?;
        if let Some(done) = self.retained_job(key, None)? {
            if done.state != TaskState::Committed {
                return Err(Error::Conflict);
            }
            return Ok(MediaCommit {
                object: key,
                revision: self.project.query().revision(),
                reused: true,
            });
        }
        let job = self
            .general
            .jobs
            .get(&key)
            .ok_or_else(|| Error::invalid("unknown media task"))?;
        let mut state = job
            .state
            .lock()
            .map_err(|_| Error::invalid("worker state"))?;
        let State::Ready(ready) = &*state else {
            return Err(Error::invalid("media task is not ready to commit"));
        };
        if self.project.query().revision() != expected {
            return Err(tom_core::Error::Conflict.into());
        }
        self.check_canonical_budget([&ready.object])?;
        let revision = self.project.register_canonical_media(
            expected,
            ready.object.clone(),
            &ready.staging.content(),
            || Ok(()),
        )?;
        *state = State::Committed;
        Ok(MediaCommit {
            object: key,
            revision,
            reused: false,
        })
    }

    pub fn media_object(&self, access: Access, key: &ObjectRef) -> Result<MediaObject> {
        access.require(Access::Query)?;
        match self.project.query().object(key) {
            Some(ObjectVersion::Media(value)) => Ok(value.as_ref().clone()),
            _ => Err(tom_core::Error::MissingReference.into()),
        }
    }

    /// A canonical read lease uses the current project writer, an immutable ObjectRef and its SHA-256.
    /// Readers that consume the path directly must compare the digest before trusting delivered bytes.
    pub fn media_read_path(&self, access: Access, key: &ObjectRef) -> Result<PathBuf> {
        access.require(Access::Read)?;
        Ok(self.project.canonical_media_path(key)?)
    }

    pub(super) fn general_call(
        &mut self,
        access: Access,
        op: &str,
        value: &Value,
    ) -> Result<Value> {
        let request = || field(value, "request");
        match op {
            "general_discover" => Ok(
                json!({"version":"1", "providers":self.media_providers(), "audio_backends":self.audio_backends(), "visual_backends":self.visual_backends(), "media_policy":self.media_policy()}),
            ),
            "general_import" => Ok(task_json(self.start_media_import(
                access,
                request()?,
                val(value, "spec")?,
            )?)),
            "general_audio" => Ok(task_json(self.start_audio_computation(
                access,
                request()?,
                val(value, "plan")?,
            )?)),
            "general_use_audio" => Ok(task_json(self.start_registered_audio_computation(
                access,
                request()?,
                val(value, "usage")?,
                val(value, "rounding")?,
                val(value, "clipping")?,
                val(value, "budget")?,
            )?)),
            "general_compose" => Ok(task_json(
                self.start_visual_composition_with_backend(
                    access,
                    request()?,
                    val(value, "plan")?,
                    value
                        .get("backend")
                        .map(|info| serde_json::from_value(info.clone()))
                        .transpose()?,
                )?,
            )),
            "general_new_ref" => {
                access.require(Access::Full)?;
                Ok(json!(self.project.new_object_ref()?))
            }
            "general_task" => Ok(task_json(self.media_task(access, request()?)?)),
            "general_cancel" => Ok(task_json(self.cancel_media_task(access, request()?)?)),
            "general_commit" => Ok(json!(self.commit_media_task(
                access,
                request()?,
                revision(value)?
            )?)),
            "general_media" | "general_media_read" => {
                let key: ObjectRef = val(value, "key")?;
                let descriptor = self.media_object(access, &key)?;
                let mut result = media_json(&descriptor)?;
                if op == "general_media_read" {
                    result["path"] = json!(self.media_read_path(access, &key)?);
                }
                Ok(result)
            }
            _ => Err(Error::invalid("general media operation")),
        }
    }
}

pub(super) fn task_json(status: TaskStatus) -> Value {
    let mut value = json!(status);
    if let Some(SourceInfo {
        streams, sha256, ..
    }) = status.sources
    {
        value["sources"]["sha256"] = json!(tom_local::hex_digest(&sha256));
        for (index, stream) in streams.into_iter().enumerate() {
            value["sources"]["streams"][index]["source_start"] =
                json!(stream.source_start.map(wire_time));
            value["sources"]["streams"][index]["time_base"] =
                json!(stream.time_base.map(wire_time));
        }
    }
    value
}

fn wire_time(t: Time) -> [String; 2] {
    let (n, d) = t.parts();
    [n.to_string(), d.to_string()]
}

fn media_json(value: &MediaObject) -> Result<Value> {
    let mut result = json!(value);
    result["sha256"] = json!(tom_local::hex_digest(&value.sha256));
    result["request_sha256"] = json!(tom_local::hex_digest(&value.request_sha256));
    result["bytes"] = json!(value.signal.byte_len()?.to_string());
    match &value.signal {
        Signal::Audio(audio) => {
            result["signal"]["audio"]["frames"] = json!(audio.frames.to_string());
            result["signal"]["audio"]["duration"] = json!(wire_time(audio.duration()?));
        }
        Signal::Visual(visual) => {
            result["signal"]["visual"]["boundaries"] = json!(
                visual
                    .boundaries
                    .iter()
                    .copied()
                    .map(wire_time)
                    .collect::<Vec<_>>()
            );
        }
    }
    if matches!(value.origin, MediaOrigin::Computed { .. }) {
        result["origin"]["computed"]["request_sha256"] = result["request_sha256"].clone();
        decimal_numbers(&mut result["origin"]["computed"]["input_ranges"]);
        decimal_numbers(&mut result["origin"]["computed"]["parameters"]);
    }
    if let MediaOrigin::Source(source) = &value.origin {
        result["origin"]["source"]["container_sha256"] =
            json!(tom_local::hex_digest(&source.container_sha256));
        result["origin"]["source"]["stream"]["source_start"] =
            json!(source.stream.source_start.map(wire_time));
        result["origin"]["source"]["stream"]["time_base"] =
            json!(source.stream.time_base.map(wire_time));
    }
    Ok(result)
}

struct Observed<'a> {
    sink: &'a mut Sink,
    progress: &'a AtomicU64,
}
impl Write for Observed<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let count = self.sink.write(data)?;
        self.progress.store(self.sink.bytes, Ordering::Relaxed);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.sink.flush()
    }
}

fn decimal_numbers(value: &mut Value) {
    match value {
        Value::Number(n) => *value = Value::String(n.to_string()),
        Value::Array(values) => values.iter_mut().for_each(decimal_numbers),
        Value::Object(values) => values.values_mut().for_each(decimal_numbers),
        _ => {}
    }
}

fn audio_id(op: crate::general::AudioOperation) -> &'static str {
    use crate::general::AudioOperation::*;
    match op {
        Copy => "tom.audio.copy/1",
        Gain { .. } => "tom.audio.gain/1",
        Mix => "tom.audio.mix/1",
        Resample { .. } => "tom.audio.resample-hold/1",
        Delay { .. } => "tom.audio.delay/1",
        OnePole { .. } => "tom.audio.one-pole/1",
    }
}
fn audio_parameters(plan: &AudioRequest) -> tom_core::computation::Parameters {
    use crate::general::{AudioOperation::*, Clipping, Rounding};
    use tom_core::computation::Parameter::{Flag, Integer, Rational};
    let mut fields = BTreeMap::from([
        (
            "exact".into(),
            Flag(plan.output.rounding == Rounding::Exact),
        ),
        (
            "saturate".into(),
            Flag(plan.output.clipping == Clipping::Saturate),
        ),
    ]);
    match plan.operation {
        Gain { factor } => {
            fields.insert("factor".into(), Rational(factor));
        }
        OnePole { alpha } => {
            fields.insert("alpha".into(), Rational(alpha));
        }
        Resample { rate } => {
            fields.insert("rate".into(), Integer(rate.into()));
        }
        Delay { frames, extend } => {
            fields.insert("delay".into(), Integer(frames.into()));
            fields.insert(
                "tail".into(),
                Integer(if extend { frames.into() } else { 0 }),
            );
        }
        _ => {}
    }
    fields
}

type PinnedAudio = (
    File,
    [u8; 32],
    crate::general::AudioSignal,
    std::ops::Range<u64>,
);
fn load_pinned_audio(items: Vec<PinnedAudio>, cancel: &Cancel) -> Result<Vec<AudioInput>> {
    let mut inputs = Vec::with_capacity(items.len());
    for (mut data, sha, signal, range) in items {
        if file_digest(&data, signal.byte_len()?, cancel)? != sha {
            return Err(tom_media::Error::Replaced.into());
        }
        data.seek(SeekFrom::Start(0))?;
        inputs.push(AudioInput {
            data: Box::new(data),
            signal,
            range,
        });
    }
    Ok(inputs)
}

pub(super) struct NativeBinding {
    staging: Scratch,
    pub object: MediaObject,
}

impl NativeBinding {
    pub fn path(&self) -> PathBuf {
        self.staging.content()
    }
}

fn decode_source(
    provider: &dyn MediaProvider,
    spec: &ImportRequest,
    path: &Path,
    directory: &Path,
    sink: &mut Sink,
    cancel: &Cancel,
    progress: &AtomicU64,
) -> Result<(Signal, crate::general::SourceEvidence, SourceInfo)> {
    let source = provider.bind(path, directory, spec.budget.temporary_bytes, cancel)?;
    let info = source.info().clone();
    sink.reserve_provider_scratch(source.scratch_bytes())?;
    let mut observed = Observed { sink, progress };
    let result = source.decode(spec.decode, &mut observed, cancel);
    observed.sink.check_budget()?;
    let (signal, evidence) = result?;
    if evidence.container_sha256 != info.sha256
        || evidence.container != info.container
        || evidence.provider != spec.provider
        || evidence.stream.stream != spec.decode.member.stream
        || evidence.channel != spec.decode.member.channel
        || !info
            .streams
            .iter()
            .any(|s| s.stream == evidence.stream.stream && s.codec == evidence.stream.codec)
    {
        return Err(Error::ContractMismatch);
    }
    Ok((signal, evidence, info))
}
