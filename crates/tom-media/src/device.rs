//! Platform-neutral device endpoint and session control, built on the F5 continuous Runtime.
use crate::continuous::{
    self, Block, Computation, Control, Fault, Format, Payload, Plan, Result, RunId, Sink, Source,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tom_core::Time;

fn invalid(what: &str) -> Fault {
    Fault::Invalid(what.into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointId {
    pub adapter: String,
    pub uid: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Input,
    Output,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EndpointInfo {
    pub id: EndpointId,
    pub adapter_version: String,
    pub platform: String,
    pub name: String,
    pub direction: Direction,
    pub format: Format,
    pub available: bool,
    pub native_handle: Option<u64>,
    pub device_buffer: usize,
    pub buffer_range: Option<(usize, usize)>,
    pub rates: Vec<(u32, u32)>,
    pub clock_domain: String,
    pub host_nanoseconds_per_tick: (u32, u32),
    pub safety_offset: Option<u32>,
    pub deadline_basis: String,
    pub device_latency: Option<u32>,
    pub stream_latency: Option<u32>,
}

/// Obtained by an application only after the user explicitly chooses this output.
pub struct OutputGrant {
    id: EndpointId,
    peak_ceiling: f32,
}
impl OutputGrant {
    /// Compatibility policy for callers that previously selected a low-level output.
    pub fn for_selected_output(id: EndpointId) -> Self {
        Self {
            id,
            peak_ceiling: 0.014,
        }
    }
    /// Bind an explicitly selected endpoint and an application-approved normalized peak.
    pub fn for_selected_output_with_peak(id: EndpointId, peak_ceiling: f32) -> Result<Self> {
        if !valid_peak(peak_ceiling) {
            return Err(invalid("invalid authorized output peak"));
        }
        Ok(Self { id, peak_ceiling })
    }
    pub fn authorizes(&self, id: &EndpointId) -> bool {
        self.id == *id
    }
    pub fn authorizes_request(&self, request: &Request) -> bool {
        self.authorizes(&request.endpoint)
            && valid_peak(request.peak_limit)
            && request.peak_limit <= self.peak_ceiling
    }
}

fn valid_peak(peak: f32) -> bool {
    peak.is_finite() && peak > 0.0 && peak <= 1.0
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnderrunPolicy {
    SilenceKeepMediaOrder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Buffering {
    pub capacity: usize,
    pub prebuffer: usize,
    pub high: usize,
    pub low: usize,
    pub warm_callbacks: usize,
    pub drain_callbacks: usize,
    pub policy: UnderrunPolicy,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostics {
    pub slots: usize,
    pub stride: usize,
    pub pcm: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelMapping {
    MonoToStereo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub endpoint: EndpointId,
    pub input: Format,
    pub expected_rate: u32,
    pub expected_period: usize,
    pub mapping: ChannelMapping,
    pub buffering: Buffering,
    pub diagnostics: Diagnostics,
    pub peak_limit: f32,
    pub source_condition: String,
    pub computation_configuration: String,
    pub require_qualified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub endpoint: EndpointId,
    pub adapter_version: String,
    pub platform: String,
    pub clock_domain: String,
    pub safety_offset: Option<u32>,
    pub format: Format,
    pub period: usize,
    pub input: Format,
    pub mapping: ChannelMapping,
    pub runtime_depth: usize,
    pub block: usize,
    pub expected_units: Option<u64>,
    pub buffering: Buffering,
    pub diagnostics: Diagnostics,
    pub peak_limit_bits: u32,
    pub source_condition: String,
    pub computation_configuration: String,
    pub stages: Vec<(String, String)>,
    pub observed_pcm: bool,
    pub deadline: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Qualification {
    pub profile: Profile,
    pub minimum_round_seconds: u32,
    pub verified_rounds: u32,
    pub evidence: String,
}

/// A trusted application may supply its own independently validated qualification records.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct QualificationCatalog(pub Vec<Qualification>);
impl QualificationCatalog {
    pub fn matching(&self, profile: &Profile) -> Option<Qualification> {
        self.0
            .iter()
            .find(|record| {
                record.profile == *profile
                    && record.minimum_round_seconds > 0
                    && record.verified_rounds > 0
                    && !record.evidence.is_empty()
            })
            .cloned()
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Position {
    pub written: u64,
    pub submitted: u64,
    pub device_frames: u64,
    pub underrun: u64,
    pub padding: u64,
    pub warm: u64,
    pub drain: u64,
    pub peak: u64,
    pub callbacks: u64,
    pub late: u64,
    pub callback_overruns: u64,
    pub clock_faults: u64,
    pub diagnostic_lost: u64,
    pub drained: bool,
    pub failed: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Callback {
    pub begin: u64,
    pub submit: u64,
    pub end: u64,
    pub now_host: u64,
    pub output_host: u64,
    pub media_start: u64,
    pub queued: u64,
    pub sequence: u64,
    pub output_sample: f64,
    pub now_sample: f64,
    pub flags: u32,
    pub now_flags: u32,
    /// 0 warmup, 1 media (including protection or EOS padding), 2 drain.
    pub phase: u32,
    pub frames: u32,
    pub valid: u32,
}
impl Callback {
    pub fn valid_clock(self) -> bool {
        self.flags & 3 == 3
            && self.now_flags & 3 == 3
            && self.output_sample.is_finite()
            && self.output_host != 0
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Anchor {
    pub run: RunId,
    pub coordinate: Time,
    pub valid_clock: bool,
    pub callback: Callback,
}

impl Anchor {
    /// A local HAL estimate within two observed callback lengths of this anchor.
    /// No physical/acoustic playback observation is implied.
    pub fn estimated_sample(self, host_tick: u64, endpoint: &EndpointInfo) -> Option<f64> {
        let Format::Audio { rate, .. } = endpoint.format else {
            return None;
        };
        let (numer, denom) = endpoint.host_nanoseconds_per_tick;
        if !self.valid_clock || denom == 0 || numer == 0 || rate == 0 {
            return None;
        }
        let elapsed = (i128::from(host_tick) - i128::from(self.callback.output_host)) as f64;
        let frames = elapsed * f64::from(numer) * f64::from(rate) / (f64::from(denom) * 1e9);
        (frames.abs() <= 2.0 * f64::from(self.callback.frames))
            .then_some(self.callback.output_sample + frames)
    }
}

/// Only the adapter's control and data threads use this interface. A platform callback may
/// consume prepared data independently; take_record has one logical consumer.
pub trait OutputEndpoint: Send + Sync {
    fn start(&self) -> Result<()>;
    fn stop(&self) -> Result<()>;
    fn verify_binding(&self) -> Result<()>;
    fn push(&self, pcm: &[f32], high: usize) -> Result<bool>;
    fn finish_input(&self);
    fn position(&self) -> Position;
    fn take_record(&self, pcm: &mut [f32]) -> Result<Option<Callback>>;
    fn host_tick(&self) -> u64;
}

pub trait DeviceAdapter: Send + Sync {
    fn discover(&self) -> Result<Vec<EndpointInfo>>;
    /// Maximum normalized sample amplitude allowed by this adapter's endpoint policy.
    fn peak_ceiling(&self, _info: &EndpointInfo) -> Result<f32> {
        Ok(1.0)
    }
    fn open(
        &self,
        grant: &OutputGrant,
        info: &EndpointInfo,
        request: &Request,
    ) -> Result<Arc<dyn OutputEndpoint>>;
}

pub fn negotiate(
    info: &EndpointInfo,
    request: &Request,
    plan: &Plan,
    stages: &[Box<dyn Computation>],
    observed_pcm: bool,
) -> Result<Profile> {
    let b = &request.buffering;
    let d = &request.diagnostics;
    let period = info.device_buffer;
    if !info.available
        || info.id != request.endpoint
        || info.direction != Direction::Output
        || info.format
            != (Format::Audio {
                rate: request.expected_rate,
                channels: 2,
            })
        || request.input
            != (Format::Audio {
                rate: request.expected_rate,
                channels: 1,
            })
        || request.expected_rate == 0
        || plan.max_units == 0
        || period == 0
        || period != request.expected_period
        || plan.max_units > period
        || plan.software_clock.is_some()
        || plan.non_waiting
    {
        return Err(invalid(
            "unavailable endpoint or incompatible device/media format",
        ));
    }
    if b.capacity > 65_536
        || b.high > b.capacity
        || b.low >= b.high
        || b.high - b.low < plan.max_units
        || b.prebuffer < period
        || b.prebuffer > b.high
        || !(1..=64).contains(&b.drain_callbacks)
        || b.warm_callbacks > 64
        || d.slots > 4096
        || (d.slots > 0 && d.stride == 0)
        || (d.pcm && (d.slots == 0 || d.slots.saturating_mul(period) > 8 * 1024 * 1024))
        || !valid_peak(request.peak_limit)
    {
        return Err(invalid(
            "invalid device buffer, diagnostics or output safety limit",
        ));
    }
    for stage in stages {
        stage.negotiate(request.input, plan.max_units)?;
    }
    Ok(Profile {
        endpoint: info.id.clone(),
        adapter_version: info.adapter_version.clone(),
        platform: info.platform.clone(),
        clock_domain: info.clock_domain.clone(),
        safety_offset: info.safety_offset,
        format: info.format,
        period,
        input: request.input,
        mapping: request.mapping,
        runtime_depth: plan.depth,
        block: plan.max_units,
        expected_units: plan.expected_units,
        buffering: b.clone(),
        diagnostics: d.clone(),
        peak_limit_bits: request.peak_limit.to_bits(),
        source_condition: request.source_condition.clone(),
        computation_configuration: request.computation_configuration.clone(),
        observed_pcm,
        stages: stages
            .iter()
            .map(|stage| {
                let c = stage.capability();
                (c.id, c.version)
            })
            .collect(),
        deadline: info.deadline_basis.clone(),
    })
}

#[derive(Default)]
struct Counters {
    waiting: AtomicU64,
    enqueued: AtomicU64,
    started: AtomicBool,
    done: AtomicBool,
    cancel: AtomicBool,
}
const ACQUIRE: Ordering = Ordering::Acquire;
const RELEASE: Ordering = Ordering::Release;

struct DeviceSink {
    endpoint: Arc<dyn OutputEndpoint>,
    id: RunId,
    config: Buffering,
    counters: Arc<Counters>,
    wake: Duration,
    peak_limit: f32,
    audit: Option<Box<dyn Sink>>,
}
impl DeviceSink {
    fn begin(&self) -> Result<()> {
        if !self.counters.started.load(ACQUIRE) {
            self.endpoint.start()?;
            self.counters.started.store(true, RELEASE);
        }
        Ok(())
    }
}
impl Sink for DeviceSink {
    fn write(&mut self, block: &Block, media: &Payload, control: &Control) -> Result<()> {
        block.require_run(self.id)?;
        if block.start != self.counters.enqueued.load(ACQUIRE) {
            return Err(invalid("noncontiguous device media"));
        }
        let data = media.audio_samples(block.units)?;
        if data
            .iter()
            .any(|sample| !sample.is_finite() || sample.abs() > self.peak_limit)
        {
            return Err(invalid("PCM outside selected device output peak"));
        }
        while !self.endpoint.push(data, self.config.high)? {
            loop {
                self.counters.waiting.fetch_add(1, Ordering::Relaxed);
                control.wait(self.wake)?;
                let pos = self.endpoint.position();
                if pos.failed {
                    return Err(Fault::Worker("failed device callback".into()));
                }
                if pos.written.saturating_sub(pos.submitted) <= self.config.low as u64 {
                    break;
                }
            }
        }
        self.counters
            .enqueued
            .fetch_add(block.units as u64, Ordering::Relaxed);
        if self.endpoint.position().written >= self.config.prebuffer as u64 {
            self.begin()?;
        }
        if let Some(audit) = self.audit.as_mut() {
            audit.write(block, media, control)?;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        self.endpoint.finish_input();
        if self.endpoint.position().written > 0 {
            self.begin()?;
        }
        if let Some(audit) = self.audit.as_mut() {
            audit.finish()?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct DeviceReport {
    pub runtime: continuous::Report,
    pub position: Position,
    pub producer_waits: u64,
    pub started: bool,
    pub released: bool,
    pub device_error: Option<String>,
    pub profile: Profile,
    pub qualification: Option<Qualification>,
}

pub struct DeviceRun {
    endpoint: Arc<dyn OutputEndpoint>,
    ctl: Control,
    counters: Arc<Counters>,
    origin: Time,
    rate: u32,
    profile: Profile,
    qualification: Option<Qualification>,
    coordinator: Option<JoinHandle<Result<DeviceReport>>>,
}
impl DeviceRun {
    pub fn id(&self) -> RunId {
        self.ctl.id()
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub fn qualification(&self) -> Option<&Qualification> {
        self.qualification.as_ref()
    }
    pub fn position(&self) -> Position {
        self.endpoint.position()
    }
    pub fn runtime_progress(&self) -> continuous::Progress {
        self.ctl.progress()
    }
    pub fn waiting(&self) -> u64 {
        self.counters.waiting.load(ACQUIRE)
    }
    pub fn is_finished(&self) -> bool {
        self.counters.done.load(ACQUIRE)
    }
    pub fn stop(&self) {
        self.ctl.stop();
    }
    pub fn cancel(&self) {
        self.counters.cancel.store(true, RELEASE);
        self.ctl.cancel();
    }
    pub fn parameter(&self, id: RunId, p: continuous::Parameter) -> Result<()> {
        if self.qualification.is_some() {
            return Err(invalid("qualified configuration requires fixed parameters"));
        }
        self.ctl.schedule(id, p)
    }
    pub fn take_record(&self, pcm: &mut [f32]) -> Result<Option<Anchor>> {
        self.endpoint
            .take_record(pcm)?
            .map(|callback| {
                let unit = i64::try_from(callback.media_start).map_err(|_| Fault::Limit)?;
                Ok(Anchor {
                    run: self.id(),
                    coordinate: self
                        .origin
                        .checked_add(Time::new(unit, i64::from(self.rate))?)?,
                    valid_clock: callback.valid_clock(),
                    callback,
                })
            })
            .transpose()
    }
    pub fn host_tick(&self) -> u64 {
        self.endpoint.host_tick()
    }
    pub fn join(mut self) -> Result<DeviceReport> {
        self.coordinator
            .take()
            .unwrap()
            .join()
            .map_err(|_| Fault::Worker("device coordinator panicked".into()))?
    }
}
impl Drop for DeviceRun {
    fn drop(&mut self) {
        if let Some(worker) = self.coordinator.take() {
            self.cancel();
            let _ = worker.join();
        }
    }
}

pub struct Launch {
    pub request: Request,
    pub plan: Plan,
    pub source: Box<dyn Source>,
    pub stages: Vec<Box<dyn Computation>>,
    pub audit: Option<Box<dyn Sink>>,
}
struct OwnedSource(Box<dyn Source>);
impl Source for OwnedSource {
    fn format(&self) -> Format {
        self.0.format()
    }
    fn read(&mut self, p: &mut Payload, c: &Control) -> Result<Option<continuous::Input>> {
        self.0.read(p, c)
    }
}

pub fn launch(
    adapter: &dyn DeviceAdapter,
    grant: &OutputGrant,
    catalog: &QualificationCatalog,
    run: Launch,
) -> Result<DeviceRun> {
    let Launch {
        request,
        plan,
        source,
        stages,
        audit,
    } = run;
    if !grant.authorizes(&request.endpoint) {
        return Err(invalid("physical device output not authorized"));
    }
    if source.format() != request.input {
        return Err(invalid("source format mismatch"));
    }
    let info = adapter
        .discover()?
        .into_iter()
        .find(|endpoint| endpoint.id == request.endpoint)
        .ok_or_else(|| invalid("selected endpoint unavailable"))?;
    let profile = negotiate(&info, &request, &plan, &stages, audit.is_some())?;
    if !grant.authorizes_request(&request) {
        return Err(invalid("device output peak not authorized"));
    }
    let endpoint_ceiling = adapter.peak_ceiling(&info)?;
    if !valid_peak(endpoint_ceiling) || request.peak_limit > endpoint_ceiling {
        return Err(invalid("device output peak exceeds adapter policy"));
    }
    let qualification = catalog.matching(&profile);
    if request.require_qualified && qualification.is_none() {
        return Err(invalid("matching device qualification required"));
    }
    let endpoint = adapter.open(grant, &info, &request)?;
    let counters = Arc::new(Counters::default());
    let wake =
        Duration::from_secs_f64((profile.period as f64) / (f64::from(request.expected_rate) * 4.0));
    let sink = DeviceSink {
        endpoint: endpoint.clone(),
        id: plan.id,
        config: request.buffering,
        counters: counters.clone(),
        wake,
        peak_limit: request.peak_limit,
        audit,
    };
    let origin = plan.origin;
    let runtime = continuous::launch(plan, OwnedSource(source), stages, sink, None)?;
    let ctl = runtime.control();
    let worker_ctl = ctl.clone();
    let native = endpoint.clone();
    let shared = counters.clone();
    let final_profile = profile.clone();
    let final_qualification = qualification.clone();
    let coordinator = thread::Builder::new()
        .name("tom-device-control".into())
        .spawn(move || {
            let mut device_error = None;
            let mut health = Instant::now();
            let mut moved = Instant::now();
            let mut last = 0;
            while !runtime.is_finished() && !shared.cancel.load(ACQUIRE) {
                let position = native.position();
                if position.device_frames != last {
                    last = position.device_frames;
                    moved = Instant::now();
                }
                if position.failed
                    || (shared.started.load(ACQUIRE) && moved.elapsed() > Duration::from_secs(4))
                {
                    device_error = Some("physical callback stopped or changed layout".into());
                } else if health.elapsed() > Duration::from_millis(250) {
                    device_error = native.verify_binding().err().map(|e| e.to_string());
                    health = Instant::now();
                }
                if device_error.is_some() {
                    worker_ctl.cancel();
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
            let result = runtime.join();
            if shared.started.load(ACQUIRE)
                && !shared.cancel.load(ACQUIRE)
                && device_error.is_none()
            {
                let until = Instant::now() + Duration::from_secs(4);
                if result
                    .as_ref()
                    .is_ok_and(|r| matches!(r.end, continuous::End::Eos | continuous::End::Stopped))
                {
                    while !native.position().drained && !shared.cancel.load(ACQUIRE) {
                        if Instant::now() >= until || native.position().failed {
                            device_error = Some("device drain failed or timed out".into());
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                } else {
                    // Permit a bounded observation of protection during upstream failure.
                    thread::sleep(Duration::from_millis(150));
                }
            }
            let released = native
                .stop()
                .map_err(|e| device_error = Some(e.to_string()))
                .is_ok();
            let position = native.position();
            shared.done.store(true, RELEASE);
            Ok(DeviceReport {
                runtime: result?,
                position,
                producer_waits: shared.waiting.load(ACQUIRE),
                started: shared.started.load(ACQUIRE),
                released,
                device_error,
                profile: final_profile,
                qualification: final_qualification,
            })
        })
        .map_err(Fault::from)?;
    Ok(DeviceRun {
        endpoint,
        ctl,
        counters,
        origin,
        rate: request.expected_rate,
        profile,
        qualification,
        coordinator: Some(coordinator),
    })
}
