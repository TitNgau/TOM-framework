//! Immutable computation contracts and the control-plane expansion of explicit wires.
use crate::{ContentRange, Error, ObjectRef, Result, Span, Time};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_DEPTH: usize = 32;
pub const MAX_NODES: usize = 1024;
pub const MAX_EDGES: usize = 4096;
pub const MAX_BUFFER_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ComputationRef(pub ObjectRef);

impl std::str::FromStr for ComputationRef {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(Self(s.parse()?))
    }
}
impl std::fmt::Display for ComputationRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Port {
    AudioMonoF32 { rate: u32 },
    NativeAudio { format: crate::media::AudioFormat },
    LinearRgba25 { width: u16, height: u16 },
    UnicodeScalars,
}

impl Port {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::AudioMonoF32 { rate } if (8000..=192000).contains(rate) => Ok(()),
            Self::LinearRgba25 { width, height }
                if *width > 0
                    && *height > 0
                    && 25 * 4 * u64::from(*width) * u64::from(*height) <= MAX_BUFFER_BYTES =>
            {
                Ok(())
            }
            Self::NativeAudio { format } => format.validate(),
            Self::UnicodeScalars => Ok(()),
            _ => Err(invalid("invalid port format")),
        }
    }

    pub fn validate_object(
        &self,
        version: &crate::ObjectVersion,
        range: Option<&ContentRange>,
    ) -> Result<()> {
        if let Some(r) = range {
            r.validate(version)?;
        }
        use crate::media::Signal;
        match (self, version, range) {
            (
                Self::NativeAudio { format },
                crate::ObjectVersion::Media(media),
                None | Some(ContentRange::AudioSamples { .. }),
            ) if matches!(media.signal, Signal::Audio(actual) if *format == actual.format) => {
                Ok(())
            }
            (
                Self::AudioMonoF32 { rate },
                crate::ObjectVersion::Audio(a),
                None | Some(ContentRange::AudioSamples { .. }),
            ) if *rate == a.pcm.sample_rate => Ok(()),
            (
                Self::LinearRgba25 { width, height },
                crate::ObjectVersion::Visual(v),
                None | Some(ContentRange::VisualFrames { start: 0, end: 25 }),
            ) if u32::from(*width) == v.width
                && u32::from(*height) == v.height
                && v.boundaries.len() == 26
                && v.boundaries
                    .iter()
                    .enumerate()
                    .all(|(i, t)| Time::new(i as i64, 25).ok().as_ref() == Some(t)) =>
            {
                Ok(())
            }
            (
                Self::UnicodeScalars,
                crate::ObjectVersion::Text(_),
                None | Some(ContentRange::TextScalars { .. }),
            ) => Ok(()),
            _ => Err(invalid("Object interpretation does not satisfy the port")),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Parameter {
    Integer(i64),
    Flag(bool),
    Rational(Time),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterContract {
    pub unit: String,
    pub default: Parameter,
    pub lower: Parameter,
    pub upper: Parameter,
}

impl ParameterContract {
    pub fn accepts(&self, value: Parameter) -> bool {
        match (self.lower, value, self.upper) {
            (Parameter::Integer(a), Parameter::Integer(v), Parameter::Integer(b)) => {
                a <= v && v <= b
            }
            (Parameter::Flag(a), Parameter::Flag(v), Parameter::Flag(b)) => a <= v && v <= b,
            (Parameter::Rational(a), Parameter::Rational(v), Parameter::Rational(b)) => {
                a <= v && v <= b
            }
            _ => false,
        }
    }
}

pub type Parameters = BTreeMap<String, Parameter>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub id: String,
    pub sha256: String,
    pub max_bytes: u64,
}

pub fn identifier(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 96
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(invalid("invalid computation identifier"));
    }
    Ok(())
}
pub fn digest(s: &str) -> Result<()> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("invalid computation resource digest"));
    }
    Ok(())
}

fn validate_resources(resources: &[Resource]) -> Result<()> {
    if resources.len() > 32 {
        return Err(Error::ResourceLimit);
    }
    let mut ids = BTreeSet::new();
    for r in resources {
        identifier(&r.id)?;
        digest(&r.sha256)?;
        if !ids.insert(&r.id) || r.max_bytes == 0 || r.max_bytes > MAX_BUFFER_BYTES {
            return Err(invalid("invalid resource requirement"));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Implementation {
    pub id: String,
    pub version: String,
    /// A host-resolved, explicitly granted implementation artifact, when used.
    pub artifact: Option<Resource>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateContract {
    Stateless,
    /// Aggregate state, history and tail are resolved from the pinned member plan.
    Composed,
    OriginReplay {
        history_parameter: String,
        tail_parameter: String,
        lookahead: u64,
    },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Compare {
    Exact,
    AbsoluteAudioPpm(u32),
    AbsolutePcm16(u16),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Wire {
    Input(String),
    Output { node: String, port: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub definition: ComputationRef,
    pub parameters: Parameters,
    pub inputs: BTreeMap<String, Wire>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterTarget {
    pub node: String,
    pub parameter: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub members: BTreeMap<String, Member>,
    pub outputs: BTreeMap<String, Wire>,
    pub expose: BTreeMap<String, Vec<ParameterTarget>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Body {
    Implementation(Implementation),
    Composite(Graph),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub key: ComputationRef,
    pub inputs: BTreeMap<String, Port>,
    pub outputs: BTreeMap<String, Port>,
    pub parameters: BTreeMap<String, ParameterContract>,
    pub resources: Vec<Resource>,
    pub body: Body,
    pub state: StateContract,
    pub compare: Compare,
    pub bytes: u64,
}

impl Definition {
    pub fn validate(&self) -> Result<()> {
        if self.outputs.is_empty()
            || self.inputs.len() > 32
            || self.outputs.len() > 32
            || self.parameters.len() > 64
            || self.bytes == 0
            || self.bytes > MAX_BUFFER_BYTES
        {
            return Err(Error::ResourceLimit);
        }
        for (id, port) in self.inputs.iter().chain(&self.outputs) {
            identifier(id)?;
            port.validate()?;
        }
        for (id, p) in &self.parameters {
            identifier(id)?;
            identifier(&p.unit)?;
            if !p.accepts(p.default) {
                return Err(invalid("parameter default violates its contract"));
            }
        }
        validate_resources(&self.resources)?;
        if let StateContract::OriginReplay {
            history_parameter,
            tail_parameter,
            lookahead,
        } = &self.state
            && (*lookahead > 192000
                || [history_parameter, tail_parameter].iter().any(|n| {
                    !self
                        .parameters
                        .get(*n)
                        .is_some_and(|c| matches!(c.lower,Parameter::Integer(v) if v>=0))
                }))
        {
            return Err(invalid("invalid state contract"));
        }
        if let Compare::AbsoluteAudioPpm(ppm) = self.compare
            && ppm > 1_000_000
        {
            return Err(invalid("invalid comparison tolerance"));
        }
        if self.compare != Compare::Exact
            && self
                .outputs
                .values()
                .any(|port| !matches!(port, Port::AudioMonoF32 { .. }))
        {
            return Err(invalid("audio comparison on a non-audio output"));
        }
        if matches!(self.body, Body::Composite(_)) != (self.state == StateContract::Composed) {
            return Err(invalid(
                "composite state follows the pinned member contracts",
            ));
        }
        match &self.body {
            Body::Implementation(i) => {
                identifier(&i.id)?;
                identifier(&i.version)?;
                if let Some(r) = &i.artifact {
                    validate_resources(std::slice::from_ref(r))?;
                }
            }
            Body::Composite(g) if g.members.is_empty() || g.members.len() > MAX_NODES => {
                return Err(Error::ResourceLimit);
            }
            _ => {}
        }
        Ok(())
    }

    pub fn resolve(&self, parameters: &Parameters) -> Result<Parameters> {
        for (name, value) in parameters {
            if !self.parameters.get(name).is_some_and(|c| c.accepts(*value)) {
                return Err(invalid("unknown or out-of-range parameter"));
            }
        }
        Ok(self
            .parameters
            .iter()
            .map(|(n, c)| (n.clone(), parameters.get(n).copied().unwrap_or(c.default)))
            .collect())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub key: ComputationRef,
    pub definition: ComputationRef,
    pub parameters: Parameters,
    pub resources: Vec<Resource>,
}

impl Configuration {
    pub fn validate(&self, definition: &Definition) -> Result<()> {
        if definition.key != self.definition {
            return Err(Error::MissingReference);
        }
        validate_resources(&self.resources)?;
        definition.resolve(&self.parameters)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectInput {
    pub object: ObjectRef,
    pub range: Option<ContentRange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseSpec {
    pub key: ComputationRef,
    pub configuration: ComputationRef,
    pub inputs: BTreeMap<String, ObjectInput>,
    pub outputs: BTreeSet<String>,
    /// Optional application time bounds, with no effect on connection order.
    pub at: Option<Span>,
}
impl UseSpec {
    pub fn validate(&self, definition: &Definition) -> Result<()> {
        if !self.inputs.keys().eq(definition.inputs.keys())
            || self.outputs.is_empty()
            || self
                .outputs
                .iter()
                .any(|port| !definition.outputs.contains_key(port))
            || self
                .at
                .is_some_and(|span| span.is_empty() || span.start() < Time::ZERO)
        {
            return Err(invalid("incomplete or incompatible Use bindings"));
        }
        Ok(())
    }
}

/// Versioned definition of an adapter's streaming computation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamDefinition {
    pub implementation: String,
    pub version: u32,
    pub configuration_schema: String,
}

/// A reusable configuration and its exact Object bindings. The adapter validates
/// its configuration schema, while Model checks the immutable input references.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamingComputation {
    pub key: ComputationRef,
    pub definition: StreamDefinition,
    pub configuration: String,
    pub configuration_sha256: String,
    pub use_inputs: Vec<ObjectInput>,
}

impl StreamingComputation {
    pub(crate) fn validate(&self) -> Result<()> {
        use sha2::{Digest, Sha256};
        identifier(&self.definition.implementation)?;
        identifier(&self.definition.configuration_schema)?;
        digest(&self.configuration_sha256)?;
        if self.definition.version == 0
            || self.configuration.is_empty()
            || self.use_inputs.is_empty()
            || format!("{:x}", Sha256::digest(self.configuration.as_bytes()))
                != self.configuration_sha256
        {
            return Err(invalid("invalid streaming computation record"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ComputationRecord {
    Definition(Definition),
    Configuration(Configuration),
    Use(UseSpec),
    Streaming(Box<StreamingComputation>),
}
impl ComputationRecord {
    pub fn key(&self) -> &ComputationRef {
        match self {
            Self::Definition(d) => &d.key,
            Self::Configuration(c) => &c.key,
            Self::Use(u) => &u.key,
            Self::Streaming(record) => &record.key,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PlanInput {
    External(String),
    Output { step: usize, port: String },
}

#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub key: ComputationRef,
    pub implementation: Implementation,
    pub parameters: Parameters,
    pub inputs: BTreeMap<String, PlanInput>,
    pub input_ports: BTreeMap<String, Port>,
    pub outputs: BTreeMap<String, Port>,
    pub state: StateContract,
    pub compare: Compare,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Compiled {
    pub compare: Compare,
    pub definition: ComputationRef,
    pub configuration: ComputationRef,
    pub parameters: Parameters,
    pub inputs: BTreeMap<String, Port>,
    pub steps: Vec<Step>,
    pub outputs: BTreeMap<String, PlanInput>,
    pub output_ports: BTreeMap<String, Port>,
    pub resources: BTreeMap<String, Resource>,
    pub edges: usize,
    pub bytes: u64,
}

type Connections = BTreeMap<String, PlanInput>;
type Wired = BTreeMap<String, (Port, PlanInput)>;

struct Compiler<'check, F> {
    resolve: F,
    cancel: &'check dyn Fn() -> Result<()>,
    steps: Vec<Step>,
    resources: BTreeMap<String, Resource>,
    path: BTreeSet<ComputationRef>,
    nodes: usize,
    edges: usize,
    bytes: u64,
}

impl<'a, F: Fn(ComputationRef) -> Option<&'a Definition>> Compiler<'_, F> {
    fn add_resources(&mut self, resources: &[Resource]) -> Result<()> {
        for resource in resources {
            if let Some(known) = self.resources.insert(resource.id.clone(), resource.clone())
                && known != *resource
            {
                return Err(invalid("conflicting resource identities"));
            }
        }
        if self
            .resources
            .values()
            .try_fold(0u64, |bytes, r| bytes.checked_add(r.max_bytes))
            .is_none_or(|n| n > MAX_BUFFER_BYTES)
        {
            return Err(Error::ResourceLimit);
        }
        Ok(())
    }

    fn edges(&mut self, additional: usize) -> Result<()> {
        self.edges += additional;
        if self.edges > MAX_EDGES {
            return Err(Error::ResourceLimit);
        }
        Ok(())
    }

    fn expand(
        &mut self,
        def: &'a Definition,
        values: &Parameters,
        inputs: Connections,
    ) -> Result<Connections> {
        (self.cancel)()?;
        if self.path.len() >= MAX_DEPTH || self.nodes == MAX_NODES {
            return Err(Error::ResourceLimit);
        }
        if !self.path.insert(def.key) {
            return Err(invalid("recursive computation definition"));
        }
        self.nodes += 1;
        def.validate()?;
        self.add_resources(&def.resources)?;
        let resolved = def.resolve(values)?;
        let outputs = match &def.body {
            Body::Implementation(i) => {
                if let Some(r) = &i.artifact {
                    self.add_resources(std::slice::from_ref(r))?;
                }
                self.bytes = self
                    .bytes
                    .checked_add(def.bytes)
                    .filter(|b| *b <= MAX_BUFFER_BYTES)
                    .ok_or(Error::ResourceLimit)?;
                let next = self.steps.len();
                self.steps.push(Step {
                    key: def.key,
                    implementation: i.clone(),
                    parameters: resolved,
                    inputs,
                    input_ports: def.inputs.clone(),
                    outputs: def.outputs.clone(),
                    state: def.state.clone(),
                    compare: def.compare.clone(),
                    bytes: def.bytes,
                });
                def.outputs
                    .keys()
                    .map(|p| {
                        (
                            p.clone(),
                            PlanInput::Output {
                                step: next,
                                port: p.clone(),
                            },
                        )
                    })
                    .collect()
            }
            Body::Composite(g) => {
                if !g.outputs.keys().eq(def.outputs.keys())
                    || !g.expose.keys().eq(def.parameters.keys())
                {
                    return Err(invalid("incomplete public output or parameter exposure"));
                }
                self.edges(
                    g.outputs.len() + g.members.values().map(|m| m.inputs.len()).sum::<usize>(),
                )?;
                let public: Wired = inputs
                    .into_iter()
                    .map(|(id, link)| (id.clone(), (def.inputs[&id].clone(), link)))
                    .collect();
                let mut configured = BTreeMap::<String, Parameters>::new();
                for (name, targets) in &g.expose {
                    if targets.is_empty() || targets.len() > MAX_NODES {
                        return Err(Error::ResourceLimit);
                    }
                    self.edges(targets.len())?;
                    for t in targets {
                        let m = g.members.get(&t.node).ok_or(Error::MissingReference)?;
                        let child = (self.resolve)(m.definition).ok_or(Error::MissingReference)?;
                        let from = &def.parameters[name];
                        let into = child
                            .parameters
                            .get(&t.parameter)
                            .ok_or(Error::MissingReference)?;
                        if from.unit != into.unit
                            || !into.accepts(from.lower)
                            || !into.accepts(from.upper)
                            || m.parameters.contains_key(&t.parameter)
                            || configured
                                .entry(t.node.clone())
                                .or_default()
                                .insert(t.parameter.clone(), resolved[name])
                                .is_some()
                        {
                            return Err(invalid("ambiguous or incompatible exposed parameter"));
                        }
                    }
                }
                let mut remaining = BTreeMap::new();
                let mut downstream = BTreeMap::<&str, Vec<&str>>::new();
                for (id, member) in &g.members {
                    identifier(id)?;
                    let mut degree = 0;
                    for wire in member.inputs.values() {
                        if let Wire::Output { node, .. } = wire {
                            if !g.members.contains_key(node) {
                                return Err(Error::MissingReference);
                            }
                            downstream.entry(node).or_default().push(id);
                            degree += 1;
                        }
                    }
                    remaining.insert(id.as_str(), degree);
                }
                let mut ready: BTreeSet<_> = remaining
                    .iter()
                    .filter_map(|(&id, &d)| (d == 0).then_some(id))
                    .collect();
                let mut done = BTreeMap::<String, Wired>::new();
                let wired =
                    |w: &Wire, port: &Port, done: &BTreeMap<String, Wired>| -> Result<PlanInput> {
                        let found = match w {
                            Wire::Input(p) => public.get(p),
                            Wire::Output { node, port } => done.get(node).and_then(|p| p.get(port)),
                        }
                        .ok_or(Error::MissingReference)?;
                        if &found.0 != port {
                            return Err(invalid("wire port format mismatch"));
                        }
                        Ok(found.1.clone())
                    };
                while let Some(id) = ready.pop_first() {
                    let member = &g.members[id];
                    let child = (self.resolve)(member.definition).ok_or(Error::MissingReference)?;
                    if !member.inputs.keys().eq(child.inputs.keys()) {
                        return Err(invalid("unbound input port"));
                    }
                    let links = member
                        .inputs
                        .iter()
                        .map(|(p, w)| Ok((p.clone(), wired(w, &child.inputs[p], &done)?)))
                        .collect::<Result<_>>()?;
                    let mut params = member.parameters.clone();
                    params.extend(configured.remove(id).unwrap_or_default());
                    let result = self.expand(child, &params, links)?;
                    done.insert(
                        id.to_owned(),
                        result
                            .into_iter()
                            .map(|(p, link)| (p.clone(), (child.outputs[&p].clone(), link)))
                            .collect(),
                    );
                    for dependent in downstream.get(id).into_iter().flatten() {
                        let degree = remaining.get_mut(dependent).unwrap();
                        *degree -= 1;
                        if *degree == 0 {
                            ready.insert(dependent);
                        }
                    }
                }
                if done.len() != g.members.len() {
                    return Err(invalid("cyclic executable wires"));
                }
                g.outputs
                    .iter()
                    .map(|(p, w)| Ok((p.clone(), wired(w, &def.outputs[p], &done)?)))
                    .collect::<Result<_>>()?
            }
        };
        self.path.remove(&def.key);
        Ok(outputs)
    }
}

pub fn compile<'a>(
    definition: &'a Definition,
    config: &Configuration,
    resolve: impl Fn(ComputationRef) -> Option<&'a Definition>,
    check: &dyn Fn() -> Result<()>,
) -> Result<Compiled> {
    config.validate(definition)?;
    let mut compiler = Compiler {
        resolve,
        cancel: check,
        steps: vec![],
        resources: BTreeMap::new(),
        path: BTreeSet::new(),
        nodes: 0,
        edges: 0,
        bytes: 0,
    };
    compiler.add_resources(&config.resources)?;
    let inputs = definition
        .inputs
        .keys()
        .map(|p| (p.clone(), PlanInput::External(p.clone())))
        .collect();
    let outputs = compiler.expand(definition, &config.parameters, inputs)?;
    Ok(Compiled {
        compare: definition.compare.clone(),
        definition: definition.key,
        configuration: config.key,
        parameters: definition.resolve(&config.parameters)?,
        inputs: definition.inputs.clone(),
        steps: compiler.steps,
        outputs,
        output_ports: definition.outputs.clone(),
        resources: compiler.resources,
        edges: compiler.edges,
        bytes: compiler.bytes,
    })
}

pub(crate) fn invalid(reason: &'static str) -> Error {
    Error::Computation(reason)
}
