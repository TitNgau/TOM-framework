use super::*;
use crate::Cancel;
use media::{Block, Computation, Control, Fault, Format, Input, Payload, Sink, Source};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tom_core::{Revision, Time};
use tom_media::continuous as media;

const MAX_AUDIO: usize = 1_000_000;
const MAX_TEXT: usize = tom_core::MAX_TEXT_BYTES;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Data {
    Audio {
        rate: u32,
        samples: Arc<Vec<f32>>,
    },
    Text(Arc<str>),
    Visual {
        width: u16,
        height: u16,
        frames: Arc<Vec<u8>>,
        bounds: Vec<Time>,
        color: String,
        alpha: String,
    },
}
impl Data {
    pub fn bytes(&self) -> usize {
        match self {
            Self::Audio { samples, .. } => 4 * samples.len(),
            Self::Text(text) => text.len(),
            Self::Visual { frames, .. } => frames.len(),
        }
    }

    pub fn port(&self) -> Result<Port> {
        let format = match self {
            Self::Audio { rate, samples } => {
                if samples.is_empty()
                    || samples.len() > MAX_AUDIO
                    || samples.iter().any(|s| !s.is_finite())
                {
                    return Err(Error::invalid("Audio input extent or nonfinite sample"));
                }
                Port::AudioMonoF32 { rate: *rate }
            }
            Self::Text(value) => {
                if value.len() > MAX_TEXT {
                    return Err(tom_core::Error::ResourceLimit.into());
                }
                Port::UnicodeScalars
            }
            Self::Visual {
                width,
                height,
                frames,
                bounds,
                color,
                alpha,
            } => {
                if color != "linear"
                    || alpha != "premultiplied"
                    || bounds != &visual_grid()
                    || frames.len() != 100 * usize::from(*width) * usize::from(*height)
                    || frames
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[..3].iter().any(|c| *c > p[3]))
                {
                    return Err(Error::invalid("25-frame linear premultiplied RGBA grid"));
                }
                Port::LinearRgba25 {
                    width: *width,
                    height: *height,
                }
            }
        };
        format.validate()?;
        Ok(format)
    }

    pub fn compare(&self, reference: &Self, contract: &Compare) -> Result<()> {
        if self.port()? != reference.port()? || self.bytes() != reference.bytes() {
            return Err(Error::ContractMismatch);
        }
        let limit = match contract {
            Compare::Exact => None,
            Compare::AbsoluteAudioPpm(n) => Some(f64::from(*n) / 1_000_000.0),
            Compare::AbsolutePcm16(n) => Some(f64::from(*n) / 32768.0),
        };
        if let (
            Some(limit),
            Self::Audio { samples, .. },
            Self::Audio {
                samples: expected, ..
            },
        ) = (limit, self, reference)
        {
            if samples
                .iter()
                .zip(expected.iter())
                .all(|(a, b)| (f64::from(*a) - f64::from(*b)).abs() <= limit)
            {
                return Ok(());
            }
        } else if self.evidence().sha256 == reference.evidence().sha256 {
            return Ok(());
        }
        Err(Error::ContractMismatch)
    }

    pub fn evidence(&self) -> DataEvidence {
        let mut hash = Sha256::new();
        let (kind, units) = match self {
            Self::Audio { samples, .. } => {
                for sample in samples.iter() {
                    hash.update(sample.to_le_bytes());
                }
                ("audio-f32le", samples.len())
            }
            Self::Text(text) => {
                hash.update(text.as_bytes());
                ("text-utf8", text.chars().count())
            }
            Self::Visual { frames, .. } => {
                hash.update(frames.as_slice());
                ("rgba8-linear-premultiplied", 25)
            }
        };
        DataEvidence {
            sha256: format!("{:x}", hash.finalize()),
            bytes: self.bytes(),
            kind,
            units,
        }
    }
}

pub fn visual_grid() -> Vec<Time> {
    (0..=25).map(|i| Time::new(i, 25).unwrap()).collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct DataEvidence {
    pub sha256: String,
    pub bytes: usize,
    pub kind: &'static str,
    pub units: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub block_units: usize,
    pub queue_depth: usize,
    pub required_sink_delay_ms: u64,
    pub timeout_ms: u64,
    pub continuous: bool,
    pub origin: Time,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            block_units: 256,
            queue_depth: 2,
            required_sink_delay_ms: 0,
            timeout_ms: 30000,
            continuous: false,
            origin: Time::ZERO,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RunReceipt {
    pub compare: Compare,
    pub id: String,
    pub revision: Option<Revision>,
    pub definition: ComputationRef,
    pub configuration: ComputationRef,
    pub plan_sha256: String,
    pub resource_sha256: BTreeMap<String, String>,
    pub inputs: BTreeMap<String, DataEvidence>,
    pub outputs: BTreeMap<String, DataEvidence>,
    pub parameters: Parameters,
    pub backend: Vec<String>,
    pub step_definitions: Vec<ComputationRef>,
    pub status: &'static str,
    pub runtime: Vec<media::Report>,
    pub elapsed_us: u128,
}

pub struct Outcome {
    pub receipt: RunReceipt,
    pub outputs: BTreeMap<String, Data>,
}

type Operator = Arc<
    dyn Fn(&Step, &BTreeMap<String, Data>, &Cancel) -> Result<BTreeMap<String, Data>> + Send + Sync,
>;

/// Explicit trusted implementations supplied by the host, keyed by the declared artifact digest.
#[derive(Default, Clone)]
pub struct Implementations(BTreeMap<(String, String, String), Operator>);
impl Implementations {
    pub fn register(
        &mut self,
        id: &str,
        version: &str,
        sha256: &str,
        operator: impl Fn(&Step, &BTreeMap<String, Data>, &Cancel) -> Result<BTreeMap<String, Data>>
        + Send
        + Sync
        + 'static,
    ) -> Result<()> {
        identifier(id)?;
        identifier(version)?;
        digest(sha256)?;
        let key = (id.into(), version.into(), sha256.into());
        if self.0.contains_key(&key) {
            return Err(Error::Conflict);
        }
        self.0.insert(key, Arc::new(operator));
        Ok(())
    }

    fn find(&self, i: &Implementation) -> Option<&Operator> {
        let artifact = i.artifact.as_ref()?;
        self.0
            .get(&(i.id.clone(), i.version.clone(), artifact.sha256.clone()))
    }
}

pub struct Prepared {
    compiled: Compiled,
    inputs: BTreeMap<String, Data>,
    options: Options,
    resource_sha256: BTreeMap<String, String>,
    implementations: Implementations,
    revision: Option<Revision>,
    hash: String,
}

impl Prepared {
    /// Prepare from a validated plan and explicit named bytes obtained by the authorized host.
    pub fn new(
        compiled: Compiled,
        inputs: BTreeMap<String, Data>,
        resources: BTreeMap<String, Vec<u8>>,
        options: Options,
        revision: Option<Revision>,
        implementations: Implementations,
        cancel: &Cancel,
    ) -> Result<Self> {
        cancel.check()?;
        if compiled.steps.len() > MAX_NODES
            || compiled.edges > MAX_EDGES
            || compiled.bytes > MAX_BUFFER_BYTES
        {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        if !inputs.keys().eq(compiled.inputs.keys())
            || !resources.keys().eq(compiled.resources.keys())
        {
            return Err(Error::invalid("grant, resource or required input missing"));
        }
        if !(1..=4096).contains(&options.block_units)
            || !(1..=32).contains(&options.queue_depth)
            || options.required_sink_delay_ms > 100
            || !(1..=30000).contains(&options.timeout_ms)
            || options.origin < Time::ZERO
        {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        let input_bytes = inputs.values().map(Data::bytes).sum::<usize>();
        if input_bytes > MAX_BUFFER_BYTES as usize {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        for (name, value) in &inputs {
            if value.port()? != compiled.inputs[name] {
                return Err(Error::invalid("actual input format differs from the plan"));
            }
        }
        let mut resource_sha256 = BTreeMap::new();
        for (id, bytes) in &resources {
            cancel.check()?;
            let grant = &compiled.resources[id];
            let hash = format!("{:x}", Sha256::digest(bytes));
            if bytes.len() as u64 > grant.max_bytes || hash != grant.sha256 {
                return Err(tom_media::Error::Replaced.into());
            }
            resource_sha256.insert(id.clone(), hash);
        }
        let mut ports = Vec::<&BTreeMap<String, Port>>::new();
        for step in &compiled.steps {
            cancel.check()?;
            if !step.inputs.keys().eq(step.input_ports.keys())
                || step.inputs.iter().any(|(name, source)| {
                    port_for(source, &compiled.inputs, &ports) != step.input_ports.get(name)
                })
            {
                return Err(Error::invalid("invalid frozen step wiring"));
            }
            ports.push(&step.outputs);
            if step
                .implementation
                .artifact
                .as_ref()
                .is_some_and(|r| compiled.resources.get(&r.id) != Some(r))
            {
                return Err(Error::Denied);
            }
            if let Some(native) = Native::from_id(&step.implementation.id) {
                verify_native(step, native)?;
            } else if implementations.find(&step.implementation).is_none() {
                return Err(Error::invalid(
                    "implementation unavailable or not authorized",
                ));
            }
        }
        if !compiled.outputs.keys().eq(compiled.output_ports.keys())
            || compiled.outputs.iter().any(|(name, source)| {
                port_for(source, &compiled.inputs, &ports) != compiled.output_ports.get(name)
            })
        {
            return Err(Error::invalid("invalid frozen output wiring"));
        }
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&compiled)?));
        Ok(Self {
            compiled,
            inputs,
            options,
            resource_sha256,
            implementations,
            revision,
            hash,
        })
    }

    pub fn run(
        self,
        id: String,
        cancel: &Cancel,
        progress: impl Fn(usize, usize),
    ) -> Result<Outcome> {
        let start = Instant::now();
        let input_evidence = self
            .inputs
            .iter()
            .map(|(id, d)| (id.clone(), d.evidence()))
            .collect();
        let mut runtime = vec![];
        let mut backend = vec![];
        let steps = &self.compiled.steps;
        let total = steps.len();
        let mut data = Vec::<BTreeMap<String, Data>>::new();
        let mut retained_bytes = self.inputs.values().map(Data::bytes).sum::<usize>();
        let mut output = if self.options.continuous {
            let [(_, input)]: [(&String, &Data); 1] = self
                .inputs
                .iter()
                .collect::<Vec<_>>()
                .try_into()
                .map_err(|_| Error::invalid("continuous plan requires one Audio input"))?;
            let Some(PlanInput::Output { step: last, port }) =
                self.compiled.outputs.values().next()
            else {
                return Err(Error::invalid("continuous plan requires a terminal output"));
            };
            if steps.is_empty()
                || self.compiled.outputs.len() != 1
                || *last + 1 != total
                || port != "out"
                || steps.iter().enumerate().any(|(index, step)| {
                    step.inputs.len() != 1
                        || step.outputs.len() != 1
                        || !matches!(
                            Native::from_id(&step.implementation.id),
                            Some(Native::Gain | Native::Delay)
                        )
                        || if index == 0 {
                            !matches!(step.inputs.get("in"), Some(PlanInput::External(_)))
                        } else {
                            step.inputs.get("in")
                                != Some(&PlanInput::Output {
                                    step: index - 1,
                                    port: "out".into(),
                                })
                        }
                })
            {
                return Err(Error::invalid(
                    "continuous graph outside approved single-source chain",
                ));
            }
            let (value, report) = audio_chain(input, steps, &self.options, cancel)?;
            runtime.push(report);
            backend.push("tom-media.continuous.chain".into());
            progress(total, total);
            BTreeMap::from([(
                self.compiled.outputs.first_key_value().unwrap().0.clone(),
                value,
            )])
        } else {
            for (position, step) in steps.iter().enumerate() {
                cancel.check()?;
                if start.elapsed() >= Duration::from_millis(self.options.timeout_ms) {
                    return Err(Error::Timeout);
                }
                let mut options = self.options.clone();
                options.timeout_ms = options
                    .timeout_ms
                    .saturating_sub(start.elapsed().as_millis() as u64)
                    .max(1);
                let input = step
                    .inputs
                    .iter()
                    .map(|(key, source)| {
                        Ok((key.clone(), locate(source, &self.inputs, &data)?.clone()))
                    })
                    .collect::<Result<_>>()?;
                let result = if let Some(native) = Native::from_id(&step.implementation.id) {
                    let (result, report) = run_native(native, step, &input, &options, cancel)?;
                    if let Some(report) = report {
                        runtime.push(report);
                    }
                    result
                } else {
                    let operator = self
                        .implementations
                        .find(&step.implementation)
                        .ok_or(Error::Denied)?;
                    operator(step, &input, cancel)?
                };
                if !result.keys().eq(step.outputs.keys()) {
                    return Err(Error::invalid("wrong result ports"));
                }
                for (name, value) in &result {
                    if value.port()? != step.outputs[name] {
                        return Err(Error::invalid("wrong result format"));
                    }
                    retained_bytes += value.bytes();
                    if retained_bytes > MAX_BUFFER_BYTES as usize {
                        return Err(tom_core::Error::ResourceLimit.into());
                    }
                }
                backend.push(step.implementation.id.clone());
                data.push(result);
                progress(position + 1, total);
            }
            self.compiled
                .outputs
                .iter()
                .map(|(key, source)| {
                    Ok((key.clone(), locate(source, &self.inputs, &data)?.clone()))
                })
                .collect::<Result<_>>()?
        };
        cancel.check()?;
        if start.elapsed() >= Duration::from_millis(self.options.timeout_ms) {
            return Err(Error::Timeout);
        }
        let outputs = output
            .iter()
            .map(|(key, value)| (key.clone(), value.evidence()))
            .collect();
        Ok(Outcome {
            receipt: RunReceipt {
                compare: self.compiled.compare,
                id,
                revision: self.revision,
                definition: self.compiled.definition,
                configuration: self.compiled.configuration,
                plan_sha256: self.hash,
                resource_sha256: self.resource_sha256,
                inputs: input_evidence,
                outputs,
                parameters: self.compiled.parameters,
                backend,
                step_definitions: self.compiled.steps.iter().map(|s| s.key).collect(),
                status: "completed",
                runtime,
                elapsed_us: start.elapsed().as_micros(),
            },
            outputs: std::mem::take(&mut output),
        })
    }
}

fn port_for<'a>(
    link: &PlanInput,
    root: &'a BTreeMap<String, Port>,
    ports: &[&'a BTreeMap<String, Port>],
) -> Option<&'a Port> {
    match link {
        PlanInput::External(name) => root.get(name),
        PlanInput::Output { step, port } => ports.get(*step)?.get(port),
    }
}
fn locate<'a>(
    link: &PlanInput,
    root: &'a BTreeMap<String, Data>,
    data: &'a [BTreeMap<String, Data>],
) -> Result<&'a Data> {
    match link {
        PlanInput::External(name) => root.get(name),
        PlanInput::Output { step, port } => data.get(*step).and_then(|s| s.get(port)),
    }
    .ok_or_else(|| Error::invalid("missing frozen plan input"))
}
fn verify_native(step: &Step, native: Native) -> Result<()> {
    let format = step
        .outputs
        .get("out")
        .ok_or_else(|| Error::invalid("missing native output"))?;
    let expected = native.definition(step.key, format.clone())?;
    if step.input_ports != expected.inputs
        || step.outputs != expected.outputs
        || step.state != expected.state
        || step.compare != expected.compare
        || Body::Implementation(step.implementation.clone()) != expected.body
        || step.bytes < expected.bytes
        || expected.resolve(&step.parameters)? != step.parameters
    {
        return Err(Error::invalid(
            "native definition differs from the execution contract",
        ));
    }
    Ok(())
}
fn integer(step: &Step, name: &str) -> Result<i64> {
    match step.parameters.get(name) {
        Some(Parameter::Integer(n)) => Ok(*n),
        _ => Err(Error::invalid("missing native numeric parameter")),
    }
}
struct Gain(f32);
impl Computation for Gain {
    fn capability(&self) -> media::Capability {
        media::Capability {
            id: "tom.gain.f32".into(),
            version: "1".into(),
            history: media::History::Stateless,
            tail: media::Tail::Zero,
            delay_samples: 0,
        }
    }
    fn activate(&mut self, _: Format, _: usize, _: &Control) -> media::Result<()> {
        Ok(())
    }
    fn process(&mut self, block: &Block, output: &mut Payload, _: &Control) -> media::Result<()> {
        for value in &mut output.audio()?[..block.units] {
            *value *= self.0;
        }
        Ok(())
    }
}
fn runtime_error(error: Fault) -> Error {
    match error {
        Fault::Cancelled => tom_media::Error::Cancelled.into(),
        Fault::Limit => tom_core::Error::ResourceLimit.into(),
        _ => Error::invalid(error.to_string()),
    }
}
struct AudioSource {
    rate: u32,
    value: Arc<Vec<f32>>,
    offset: usize,
}
impl Source for AudioSource {
    fn format(&self) -> Format {
        Format::Audio {
            rate: self.rate,
            channels: 1,
        }
    }
    fn read(&mut self, payload: &mut Payload, control: &Control) -> media::Result<Option<Input>> {
        control.check()?;
        let dest = payload.audio()?;
        let count = dest.len().min(self.value.len() - self.offset);
        if count == 0 {
            return Ok(None);
        }
        dest[..count].copy_from_slice(&self.value[self.offset..self.offset + count]);
        self.offset += count;
        Ok(Some(Input {
            units: count,
            interval: None,
        }))
    }
}
fn source(data: &Data) -> Result<AudioSource> {
    match data {
        Data::Audio { rate, samples } => Ok(AudioSource {
            rate: *rate,
            value: samples.clone(),
            offset: 0,
        }),
        _ => Err(Error::invalid("Audio input required")),
    }
}
#[derive(Clone)]
struct Collect {
    buffers: Arc<Mutex<Vec<f32>>>,
    wait_ms: u64,
    capacity: usize,
}
impl Collect {
    fn new(capacity: usize, wait_ms: u64) -> Self {
        Self {
            buffers: Arc::new(Mutex::new(Vec::with_capacity(capacity))),
            wait_ms,
            capacity,
        }
    }
    fn take(&self) -> Vec<f32> {
        std::mem::take(&mut self.buffers.lock().unwrap())
    }
}
impl Sink for Collect {
    fn write(&mut self, block: &Block, data: &Payload, control: &Control) -> media::Result<()> {
        if self.wait_ms != 0 {
            control.wait(Duration::from_millis(self.wait_ms))?;
        }
        let mut buffer = self.buffers.lock().unwrap();
        if buffer.len() + block.units > self.capacity {
            return Err(Fault::Limit);
        }
        buffer.extend_from_slice(data.audio_samples(block.units)?);
        Ok(())
    }
}
fn start_audio(
    source: impl Source + 'static,
    stages: Vec<Box<dyn Computation>>,
    sink: impl Sink + 'static,
    frames: usize,
    tail: usize,
    opts: &Options,
    cancel: &Cancel,
) -> Result<media::Report> {
    if frames == 0 || frames + tail > MAX_AUDIO || stages.len() > 32 {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    let native = media::Plan {
        id: media::RunId::fresh().map_err(runtime_error)?,
        origin: opts.origin,
        max_units: opts.block_units,
        depth: opts.queue_depth,
        byte_budget: 16 * 1024 * 1024,
        expected_units: Some(frames as u64),
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: tail as u64,
        trace_limit: 16,
        trace_stride: 1,
        software_clock: None,
    };
    let start = Instant::now();
    let run = media::launch(native, source, stages, sink, None).map_err(runtime_error)?;
    let mut timed_out = false;
    while !run.is_finished() {
        if start.elapsed() >= Duration::from_millis(opts.timeout_ms) {
            run.control().cancel();
            timed_out = true;
            break;
        }
        if cancel.check().is_err() {
            run.control().cancel();
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let report = run.join().map_err(runtime_error)?;
    cancel.check()?;
    if timed_out {
        return Err(Error::Timeout);
    }
    if !matches!(report.end, media::End::Eos)
        || report.progress.delivered != frames as u64
        || report.progress.tail != tail as u64
    {
        return Err(Error::invalid(format!(
            "continuous runtime terminated: {:?}",
            report.end
        )));
    }
    Ok(report)
}
fn audio_chain(
    input: &Data,
    steps: &[Step],
    opts: &Options,
    cancel: &Cancel,
) -> Result<(Data, media::Report)> {
    let source = source(input)?;
    let frames = source.value.len();
    let rate = source.rate;
    let mut tail = 0;
    let mut stages: Vec<Box<dyn Computation>> = vec![];
    for step in steps {
        match Native::from_id(&step.implementation.id) {
            Some(Native::Gain) => {
                stages.push(Box::new(Gain(integer(step, "milli")? as f32 / 1000.0)))
            }
            Some(Native::Delay) => {
                let delay = integer(step, "frames")? as usize;
                tail += delay;
                stages.push(Box::new(
                    media::Delay::new(delay, integer(step, "milli")? as f32 / 1000.0)
                        .map_err(runtime_error)?,
                ));
            }
            _ => return Err(Error::invalid("unsupported serial runtime stage")),
        }
    }
    if frames + tail > MAX_AUDIO {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    let sink = Collect::new(frames + tail, opts.required_sink_delay_ms);
    let report = start_audio(source, stages, sink.clone(), frames, tail, opts, cancel)?;
    Ok((
        Data::Audio {
            rate,
            samples: Arc::new(sink.take()),
        },
        report,
    ))
}
fn visual(width: u16, height: u16, frames: Vec<u8>) -> Data {
    Data::Visual {
        width,
        height,
        frames: Arc::new(frames),
        bounds: visual_grid(),
        color: "linear".into(),
        alpha: "premultiplied".into(),
    }
}
fn run_native(
    kind: Native,
    step: &Step,
    inputs: &BTreeMap<String, Data>,
    opts: &Options,
    cancel: &Cancel,
) -> Result<(BTreeMap<String, Data>, Option<media::Report>)> {
    let mut report = None;
    let value = match kind {
        Native::Gain | Native::Delay => {
            let (value, r) = audio_chain(&inputs["in"], std::slice::from_ref(step), opts, cancel)?;
            report = Some(r);
            value
        }
        Native::Pulse => {
            let Port::AudioMonoF32 { rate } = step.outputs["out"] else {
                unreachable!()
            };
            let mut samples = vec![0.0; integer(step, "frames")? as usize];
            samples[0] = integer(step, "amplitude")? as f32 / 32768.0;
            Data::Audio {
                rate,
                samples: Arc::new(samples),
            }
        }
        Native::Mix => {
            let a = source(&inputs["a"])?;
            let b = source(&inputs["b"])?;
            let capacity = a.value.len();
            let rate = a.rate;
            let span = |n| Range {
                start: 0,
                end: n as u64,
            };
            let right = b.value.len();
            let joined = media::AlignedAudio::new(
                (Box::new(a), span(capacity)),
                (Box::new(b), span(right)),
                opts.block_units,
                media::GapPolicy::Reject,
            )
            .map_err(runtime_error)?;
            let sink = Collect::new(capacity, opts.required_sink_delay_ms);
            let r = start_audio(joined, vec![], sink.clone(), capacity, 0, opts, cancel)?;
            report = Some(r);
            Data::Audio {
                rate,
                samples: Arc::new(sink.take()),
            }
        }
        Native::Split => {
            let input = source(&inputs["in"])?;
            let frames = input.value.len();
            let rate = input.rate;
            let a = Collect::new(frames, 0);
            let b = Collect::new(frames, opts.required_sink_delay_ms);
            let r = start_audio(
                input,
                vec![],
                media::RequiredBranches(a.clone(), b.clone()),
                frames,
                0,
                opts,
                cancel,
            )?;
            let output = |source: &Collect| Data::Audio {
                rate,
                samples: Arc::new(source.take()),
            };
            return Ok((
                BTreeMap::from([("out".into(), output(&a)), ("copy".into(), output(&b))]),
                Some(r),
            ));
        }
        Native::TextSlice => {
            let Data::Text(text) = &inputs["in"] else {
                unreachable!()
            };
            let lo = integer(step, "start")? as usize;
            let hi = integer(step, "end")? as usize;
            if hi < lo {
                return Err(tom_core::Error::IncompatibleRange.into());
            }
            let mut positions = text.char_indices().map(|(i, _)| i).chain([text.len()]);
            let start = positions
                .nth(lo)
                .ok_or(tom_core::Error::IncompatibleRange)?;
            let end = if hi == lo {
                start
            } else {
                positions
                    .nth(hi - lo - 1)
                    .ok_or(tom_core::Error::IncompatibleRange)?
            };
            Data::Text(Arc::from(&text[start..end]))
        }
        Native::TextConcat => {
            let (Data::Text(a), Data::Text(b)) = (&inputs["a"], &inputs["b"]) else {
                unreachable!()
            };
            if a.len() + b.len() > MAX_TEXT {
                return Err(tom_core::Error::ResourceLimit.into());
            }
            Data::Text(Arc::from(format!("{a}{b}")))
        }
        Native::Color => {
            let Port::LinearRgba25 { width, height } = step.outputs["out"] else {
                unreachable!()
            };
            let p = [
                integer(step, "r")? as u8,
                integer(step, "g")? as u8,
                integer(step, "b")? as u8,
                integer(step, "a")? as u8,
            ];
            if p[..3].iter().any(|value| *value > p[3]) {
                return Err(Error::invalid("color is not premultiplied"));
            }
            visual(
                width,
                height,
                p.repeat(25 * usize::from(width) * usize::from(height)),
            )
        }
        Native::Crossfade => {
            let (
                Data::Visual {
                    width,
                    height,
                    frames: a,
                    ..
                },
                Data::Visual { frames: b, .. },
            ) = (&inputs["a"], &inputs["b"])
            else {
                unreachable!()
            };
            let frame = 4 * usize::from(*width) * usize::from(*height);
            let mut result = Vec::with_capacity(frame * 25);
            for (index, (a, b)) in a.chunks_exact(frame).zip(b.chunks_exact(frame)).enumerate() {
                cancel.check()?;
                let i = index as u16;
                result.extend(a.iter().zip(b).map(|(&a, &b)| {
                    let numerator = u16::from(a) * (24 - i) + u16::from(b) * i;
                    let whole = numerator / 24;
                    let remainder = numerator % 24;
                    (whole + u16::from(remainder > 12 || remainder == 12 && whole % 2 == 1)) as u8
                }));
            }
            visual(*width, *height, result)
        }
    };
    Ok((BTreeMap::from([("out".into(), value)]), report))
}

pub fn as_value(outcome: &Outcome) -> Value {
    serde_json::json!({"receipt":outcome.receipt})
}

pub fn new_run_id() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| tom_core::Error::IdentityUnavailable)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub fn write_output(data: &Data, destination: &std::path::Path, cancel: &Cancel) -> Result<()> {
    match data {
        Data::Visual {
            width,
            height,
            frames,
            ..
        } => {
            data.port()?;
            Ok(tom_media::write_linear_rgba25(
                &tom_media::Ffmpeg::default(),
                *width,
                *height,
                frames,
                destination,
                cancel,
            )?)
        }
        Data::Audio { samples, .. } => {
            let source = source(data)?;
            let frames = samples.len();
            let sink =
                media::FloatWav::create(destination, source.format()).map_err(runtime_error)?;
            let receipt = sink.receipt();
            start_audio(source, vec![], sink, frames, 0, &Options::default(), cancel)?;
            if receipt.published().is_none() {
                return Err(Error::invalid("WAV was not published"));
            }
            Ok(())
        }
        Data::Text(text) => write_bytes(destination, text.as_bytes(), cancel),
    }
}

pub(crate) fn write_bytes(
    destination: &std::path::Path,
    bytes: &[u8],
    cancel: &Cancel,
) -> Result<()> {
    let tmp = destination.with_file_name(format!(".tom-computation-{}.pending", new_run_id()?));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    let result = (|| {
        for chunk in bytes.chunks(65536) {
            cancel.check()?;
            file.write_all(chunk)?;
        }
        file.sync_all()?;
        cancel.check()?;
        std::fs::hard_link(&tmp, destination)?;
        Ok::<_, Error>(())
    })();
    let _ = std::fs::remove_file(tmp);
    result
}

pub(crate) fn write_exact_pcm16(
    rate: u32,
    samples: &[f32],
    output: &std::path::Path,
    cancel: &Cancel,
) -> Result<()> {
    let length = u32::try_from(samples.len() * 2).map_err(|_| tom_core::Error::ResourceLimit)?;
    let mut bytes = Vec::with_capacity(44 + length as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + length).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(length.to_le_bytes());
    for sample in samples {
        let scaled = *sample * 32768.0;
        if !(-32768.0..=32767.0).contains(&scaled)
            || scaled.fract() != 0.0
            || *sample == 0.0 && sample.is_sign_negative()
        {
            return Err(Error::invalid(
                "Audio requires an explicit conversion to the S16LE Object port",
            ));
        }
        bytes.extend((scaled as i16).to_le_bytes());
    }
    write_bytes(output, &bytes, cancel)
}
