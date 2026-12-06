//! Optional trusted VST3 bridge. The Rust process never loads a plugin library.
use super::*;
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const MAX_MESSAGE: usize = 256 * 1024;
const POLL: Duration = Duration::from_millis(2);

#[derive(Clone)]
pub struct Settings {
    pub worker: PathBuf,
    pub plugin: PathBuf,
    pub class_id: Option<String>,
    pub timeout: Duration,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Info {
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub latency: u32,
    pub tail: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub max_frames: usize,
    pub parameters: Vec<ParameterInfo>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ParameterInfo {
    pub id: u32,
    pub title: String,
    pub default: f64,
    pub normalized: f64,
    pub flags: u32,
    pub steps: u32,
}
#[derive(Clone, Debug, Serialize)]
pub struct Opened {
    pub pid: u32,
    pub before: Info,
    pub active: Info,
}
#[derive(Clone)]
pub struct Configuration {
    pub class_id: String,
    pub version: String,
    bytes: Vec<u8>,
}
impl Configuration {
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

struct Request {
    op: u32,
    body: Vec<u8>,
}

struct Worker {
    child: Child,
    requests: Option<SyncSender<Request>>,
    results: Receiver<Result<Vec<u8>>>,
    io_thread: Option<JoinHandle<()>>,
    buffer: Vec<u8>,
    timeout: Duration,
}

/// Check portable host limits. Use inspect for the actual plugin bus and format decision.
pub fn supports_format(format: Format, max_units: usize) -> Result<()> {
    if matches!(
        format,
        Format::Audio {
            rate: 8000..=384000,
            channels: 1..=2
        }
    ) && (1..=8192).contains(&max_units)
    {
        Ok(())
    } else {
        Err(invalid("unsupported VST3 host format"))
    }
}

impl Worker {
    fn start(settings: &Settings, format: Format, max_frames: usize) -> Result<Self> {
        supports_format(format, max_frames)?;
        let Format::Audio { rate, channels } = format else {
            unreachable!()
        };
        if settings.timeout.is_zero() || settings.timeout > Duration::from_secs(60) {
            return Err(invalid("unsupported VST3 worker timeout"));
        }
        if !settings.worker.is_absolute() || !settings.plugin.is_absolute() {
            return Err(invalid("use authorized absolute worker and plugin paths"));
        }
        let mut child = Command::new(&settings.worker)
            .arg(&settings.plugin)
            .arg(settings.class_id.as_deref().unwrap_or_default())
            .arg(channels.to_string())
            .arg(max_frames.to_string())
            .arg(rate.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (requests, inbox) = mpsc::sync_channel::<Request>(1);
        let (outbox, results) = mpsc::sync_channel(1);
        let io_thread = match thread::Builder::new()
            .name("tom-vst3-data".into())
            .spawn(move || {
                while let Ok(request) = inbox.recv() {
                    let mut body = request.body;
                    let result = (|| -> Result<()> {
                        if request.op != 0 {
                            let size = u32::try_from(body.len()).map_err(|_| Fault::Limit)?;
                            input.write_all(&request.op.to_le_bytes())?;
                            input.write_all(&size.to_le_bytes())?;
                            input.write_all(&body)?;
                            input.flush()?;
                        }
                        let mut header = [0; 8];
                        output
                            .read_exact(&mut header)
                            .map_err(|e| Fault::Worker(format!("worker disconnected: {e}")))?;
                        let status = u32::from_le_bytes(header[..4].try_into().unwrap());
                        let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
                        if size > MAX_MESSAGE {
                            return Err(Fault::Limit);
                        }
                        body.resize(size, 0);
                        output.read_exact(&mut body)?;
                        if status != 0 {
                            return Err(Fault::Worker(String::from_utf8_lossy(&body).into_owned()));
                        }
                        Ok(())
                    })();
                    let failed = result.is_err();
                    if outbox.send(result.map(|()| body)).is_err() || failed || request.op == 6 {
                        break;
                    }
                }
            }) {
            Ok(worker) => worker,
            Err(reason) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(reason.into());
            }
        };
        Ok(Self {
            child,
            requests: Some(requests),
            results,
            io_thread: Some(io_thread),
            buffer: Vec::with_capacity(max_frames * usize::from(channels) * 4),
            timeout: settings.timeout,
        })
    }

    fn call(&mut self, op: u32, control: Option<&Control>) -> Result<&[u8]> {
        let result = self.exchange(op, control);
        if result.is_err() {
            self.terminate();
        }
        result?;
        Ok(&self.buffer)
    }

    fn exchange(&mut self, op: u32, control: Option<&Control>) -> Result<()> {
        if let Some(control) = control {
            control.check()?;
        }
        let request = Request {
            op,
            body: std::mem::take(&mut self.buffer),
        };
        self.requests
            .as_ref()
            .ok_or_else(|| invalid("worker already released"))?
            .try_send(request)
            .map_err(|_| Fault::Worker("worker request channel closed".into()))?;
        let deadline = Instant::now() + self.timeout;
        loop {
            if let Some(control) = control {
                control.check()?;
            }
            let time = deadline
                .checked_duration_since(Instant::now())
                .ok_or(Fault::Timeout)?;
            match self.results.recv_timeout(time.min(POLL)) {
                Ok(response) => {
                    self.buffer = response?;
                    if let Some(control) = control {
                        control.check()?;
                    }
                    return Ok(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Fault::Worker("worker reply channel closed".into()));
                }
            }
        }
    }

    fn describe(&mut self, op: u32, control: Option<&Control>) -> Result<Info> {
        self.buffer.clear();
        serde_json::from_slice(self.call(op, control)?)
            .map_err(|e| Fault::Worker(format!("invalid worker description: {e}")))
    }
    fn finish(&mut self, control: Option<&Control>) -> Result<()> {
        self.buffer.clear();
        self.call(6, control)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            if let Some(control) = control {
                control.check()?;
            }
            if let Some(status) = self.child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(Fault::Worker(format!("worker cleanup: {status}")))
                };
            }
            if Instant::now() >= deadline {
                return Err(Fault::Timeout);
            }
            thread::sleep(POLL);
        }
    }
    fn terminate(&mut self) {
        self.requests.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(thread) = self.io_thread.take() {
            let _ = thread.join();
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Probe a caller-authorized instance and optionally capture its opaque configuration.
pub fn inspect(
    settings: &Settings,
    format: Format,
    limit: usize,
    save: bool,
) -> Result<(Info, Option<Configuration>)> {
    let mut worker = Worker::start(settings, format, limit)?;
    let info = worker.describe(0, None)?;
    let state = if save {
        worker.buffer.clear();
        let bytes = worker.call(4, None)?.to_vec();
        Some(Configuration {
            class_id: info.class_id.clone(),
            version: info.version.clone(),
            bytes,
        })
    } else {
        None
    };
    worker.finish(None)?;
    Ok((info, state))
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct DspTimings {
    pub calls: u64,
    pub max_ns: u64,
    pub sum_ns: u64,
    /// One sample per eight calls, with at most 4,096 stored observations.
    pub sampled_ns: Vec<u64>,
}
#[derive(Clone, Default)]
pub struct Observation {
    receipt: Arc<Mutex<Option<Opened>>>,
    saved: Arc<Mutex<Option<Configuration>>>,
    timings: Arc<Mutex<DspTimings>>,
}
impl Observation {
    pub fn timings(&self) -> DspTimings {
        self.timings.lock().unwrap().clone()
    }
    pub fn saved_configuration(&self) -> Option<Configuration> {
        self.saved.lock().unwrap().clone()
    }
    pub fn opened(&self) -> Option<Opened> {
        self.receipt.lock().unwrap().clone()
    }
}

pub struct Vst3 {
    settings: Settings,
    initial: Vec<(u32, f64)>,
    restore: Option<Configuration>,
    worker: Option<Worker>,
    observation: Observation,
    channels: usize,
    save_on_stop: bool,
}
impl Vst3 {
    pub fn new(
        settings: Settings,
        initial: Vec<(u32, f64)>,
        restore: Option<Configuration>,
    ) -> Result<(Self, Observation)> {
        if initial.len() > 128 || initial.iter().any(|(_, v)| !(0.0..=1.0).contains(v)) {
            return Err(invalid("unsupported initial parameter list"));
        }
        let observation = Observation::default();
        Ok((
            Self {
                settings,
                initial,
                restore,
                worker: None,
                observation: observation.clone(),
                channels: 0,
                save_on_stop: false,
            },
            observation,
        ))
    }
    pub fn save_on_stop(mut self) -> Self {
        self.save_on_stop = true;
        self
    }

    fn worker(&mut self) -> Result<&mut Worker> {
        self.worker
            .as_mut()
            .ok_or_else(|| invalid("VST3 worker inactive"))
    }
}
fn set(worker: &mut Worker, id: u32, value: f64, ctl: &Control) -> Result<()> {
    if !(0.0..=1.0).contains(&value) {
        return Err(invalid("VST3 normalized parameter"));
    }
    worker.buffer.clear();
    worker.buffer.extend(id.to_le_bytes());
    worker.buffer.extend(value.to_le_bytes());
    let response = worker.call(3, Some(ctl))?;
    if !response.is_empty() {
        return Err(invalid("invalid parameter acknowledgement"));
    }
    Ok(())
}

impl Computation for Vst3 {
    fn negotiate(&self, format: Format, max_units: usize) -> Result<()> {
        supports_format(format, max_units)
    }
    fn capability(&self) -> Capability {
        let active = self.observation.opened().map(|o| o.active);
        let tail = match active.as_ref().map(|info| info.tail) {
            Some(0) => Tail::Zero,
            None | Some(u32::MAX) => Tail::Unknown,
            Some(units) => Tail::Finite(units.into()),
        };
        Capability {
            id: "tom.continuous.vst3".into(),
            version: "1".into(),
            history: History::ConfigurationOnly,
            tail,
            delay_samples: active.map_or(0, |info| info.latency),
        }
    }
    fn activate(&mut self, format: Format, limit: usize, ctl: &Control) -> Result<()> {
        if self.worker.is_some() {
            return Err(invalid("VST3 already initialized"));
        }
        let Format::Audio { rate, channels } = format else {
            return Err(invalid("VST3 requires Audio"));
        };
        let mut worker = Worker::start(&self.settings, format, limit)?;
        let before = worker.describe(0, Some(ctl))?;
        if let Some(config) = &self.restore {
            if config.class_id != before.class_id || config.version != before.version {
                return Err(invalid("configuration plugin class/version mismatch"));
            }
            worker.buffer.clear();
            worker.buffer.extend_from_slice(&config.bytes);
            worker.call(5, Some(ctl))?;
        }
        for &(id, value) in &self.initial {
            set(&mut worker, id, value, ctl)?;
        }
        let active = worker.describe(1, Some(ctl))?;
        if (active.sample_rate, active.channels, active.max_frames) != (rate, channels, limit)
            || before.class_id != active.class_id
            || before.version != active.version
        {
            return Err(invalid("native negotiation changed"));
        }
        self.channels = usize::from(channels);
        *self.observation.timings.lock().unwrap() = DspTimings {
            sampled_ns: Vec::with_capacity(4096),
            ..Default::default()
        };
        *self.observation.receipt.lock().unwrap() = Some(Opened {
            pid: worker.child.id(),
            before,
            active,
        });
        self.worker = Some(worker);
        Ok(())
    }
    fn process(&mut self, block: &Block, data: &mut Payload, ctl: &Control) -> Result<()> {
        block.require_run(ctl.id())?;
        let values = &mut data.audio()?[..block.units * self.channels];
        let worker = self.worker()?;
        worker.buffer.clear();
        for sample in values.iter() {
            worker.buffer.extend(sample.to_le_bytes());
        }
        let reply = worker.call(2, Some(ctl))?;
        let pcm_bytes = values.len() * 4;
        if reply.len() != pcm_bytes + 8 {
            return Err(invalid("incorrect native PCM response length"));
        }
        let (pcm, elapsed) = reply.split_at(pcm_bytes);
        for (sample, bytes) in values.iter_mut().zip(pcm.as_chunks::<4>().0) {
            *sample = f32::from_le_bytes(*bytes);
        }
        let elapsed = u64::from_le_bytes(elapsed.try_into().unwrap());
        let mut timings = self.observation.timings.lock().unwrap();
        if timings.calls.is_multiple_of(8) && timings.sampled_ns.len() < 4096 {
            timings.sampled_ns.push(elapsed);
        }
        timings.calls += 1;
        timings.max_ns = timings.max_ns.max(elapsed);
        timings.sum_ns = timings.sum_ns.saturating_add(elapsed);
        Ok(())
    }
    fn parameter(&mut self, id: u32, value: f64, ctl: &Control) -> Result<()> {
        set(self.worker()?, id, value, ctl)
    }
    fn deactivate(&mut self, ctl: &Control) -> Result<()> {
        let mut worker = self.worker.take().ok_or_else(|| invalid("VST3 inactive"))?;
        let saved = if self.save_on_stop {
            let info = self
                .observation
                .opened()
                .ok_or_else(|| invalid("missing native observation"))?
                .active;
            worker.buffer.clear();
            let bytes = worker.call(4, Some(ctl))?.to_vec();
            Some(Configuration {
                class_id: info.class_id,
                version: info.version,
                bytes,
            })
        } else {
            None
        };
        worker.finish(Some(ctl))?;
        *self.observation.saved.lock().unwrap() = saved;
        Ok(())
    }
}
