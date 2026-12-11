use super::{
    AudioFormat, AudioOperation, AudioOutput, AudioRequest, AudioSelection, Budget, Clipping,
    Rounding, TaskStatus,
};
use crate::{Access, Error, Result, Session};
use std::collections::BTreeMap;
use tom_core::{
    ContentRange, Time,
    computation::{
        Body, Compare, ComputationRecord, ComputationRef, Definition, Implementation, Parameter,
        ParameterContract, Parameters, Port, StateContract,
    },
    media::Signal,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioBuiltin {
    Copy,
    Gain,
    Delay,
    OnePole,
    Mix,
}

impl AudioBuiltin {
    fn id(self) -> &'static str {
        match self {
            Self::Copy => "tom.audio.copy",
            Self::Gain => "tom.audio.gain",
            Self::Delay => "tom.audio.delay",
            Self::OnePole => "tom.audio.one-pole",
            Self::Mix => "tom.audio.mix",
        }
    }

    /// Definition for the in-process bounded reference executor. The available
    /// formats and quantum remain part of the execution service's capability.
    pub fn definition(
        self,
        key: ComputationRef,
        input: AudioFormat,
        output: AudioFormat,
    ) -> Result<Definition> {
        if input.rate != output.rate || output.valid_bits != output.sample.bits() {
            return Err(Error::invalid("native audio output rate or precision"));
        }
        let primary = Port::NativeAudio { format: input };
        let inputs = if self == Self::Mix {
            BTreeMap::from([("a".into(), primary.clone()), ("b".into(), primary)])
        } else {
            BTreeMap::from([("in".into(), primary)])
        };
        let mut parameters = BTreeMap::new();
        let mut param = |name: &str, unit: &str, lower, default, upper| {
            parameters.insert(
                name.into(),
                ParameterContract {
                    unit: unit.into(),
                    lower,
                    default,
                    upper,
                },
            );
        };
        let int = Parameter::Integer;
        let rat = |n, d| Parameter::Rational(Time::new(n, d).expect("fixed nonzero denominator"));
        let state = match self {
            Self::Gain => {
                param("factor", "ratio", rat(-16, 1), rat(1, 1), rat(16, 1));
                StateContract::Stateless
            }
            Self::Delay => {
                param("delay", "samples", int(1), int(1), int(192_000));
                let flag = Parameter::Flag;
                param("extend", "bool", flag(false), flag(true), flag(true));
                param("tail", "samples", int(0), int(1), int(192_000));
                StateContract::OriginReplay {
                    history_parameter: "delay".into(),
                    tail_parameter: "tail".into(),
                    lookahead: 0,
                }
            }
            Self::OnePole => {
                param("alpha", "ratio", rat(1, 1_000_000), rat(1, 2), rat(1, 1));
                param("origin_state", "samples", int(0), int(0), int(0));
                StateContract::OriginReplay {
                    history_parameter: "origin_state".into(),
                    tail_parameter: "origin_state".into(),
                    lookahead: 0,
                }
            }
            Self::Copy | Self::Mix => StateContract::Stateless,
        };
        Ok(Definition {
            key,
            inputs,
            outputs: BTreeMap::from([("out".into(), Port::NativeAudio { format: output })]),
            parameters,
            resources: vec![],
            body: Body::Implementation(Implementation {
                id: self.id().into(),
                version: "1".into(),
                artifact: None,
            }),
            state,
            compare: Compare::Exact,
            bytes: 4 * 1024 * 1024,
        })
    }

    fn operation(id: &str, p: &Parameters) -> Result<AudioOperation> {
        let rational = |name| match p.get(name) {
            Some(Parameter::Rational(value)) => Ok(*value),
            _ => Err(Error::ContractMismatch),
        };
        let integer = |name| match p.get(name) {
            Some(Parameter::Integer(value)) => {
                u32::try_from(*value).map_err(|_| Error::ContractMismatch)
            }
            _ => Err(Error::ContractMismatch),
        };
        Ok(match id {
            "tom.audio.copy" if p.is_empty() => AudioOperation::Copy,
            "tom.audio.mix" if p.is_empty() => AudioOperation::Mix,
            "tom.audio.gain" => AudioOperation::Gain {
                factor: rational("factor")?,
            },
            "tom.audio.one-pole" if integer("origin_state")? == 0 => AudioOperation::OnePole {
                alpha: rational("alpha")?,
            },
            "tom.audio.delay" => {
                let delay = integer("delay")?;
                let Some(&Parameter::Flag(extend)) = p.get("extend") else {
                    return Err(Error::ContractMismatch);
                };
                if integer("tail")? != if extend { delay } else { 0 } {
                    return Err(Error::ContractMismatch);
                }
                AudioOperation::Delay {
                    frames: delay,
                    extend,
                }
            }
            _ => return Err(Error::invalid("no compatible native audio kernel")),
        })
    }
}

impl Session {
    pub fn start_registered_audio_computation(
        &mut self,
        access: Access,
        request: &str,
        usage: ComputationRef,
        rounding: Rounding,
        clipping: Clipping,
        budget: Budget,
    ) -> Result<TaskStatus> {
        access.require(Access::Full)?;
        let query = self.project().query();
        let Some(ComputationRecord::Use(spec)) = query.computation(usage) else {
            return Err(tom_core::Error::MissingReference.into());
        };
        let compiled = query.compile_computation(spec.configuration, &|| Ok(()))?;
        if !compiled.resources.is_empty() || spec.outputs.len() != 1 || spec.at.is_some() {
            return Err(Error::ContractMismatch);
        }
        let output_name = spec.outputs.iter().next().unwrap();
        let Some(Port::NativeAudio { format }) = compiled.output_ports.get(output_name) else {
            return Err(Error::ContractMismatch);
        };
        let inputs = spec
            .inputs
            .iter()
            .map(|(name, input)| {
                let Some(tom_core::ObjectVersion::Media(object)) = query.object(&input.object)
                else {
                    return Err(tom_core::Error::MissingReference.into());
                };
                let Signal::Audio(audio) = object.signal else {
                    return Err(Error::ContractMismatch);
                };
                let (start, end) = match input.range {
                    Some(ContentRange::AudioSamples { start, end }) => (start, end),
                    None => (0, audio.frames),
                    _ => return Err(Error::ContractMismatch),
                };
                Ok((
                    name.clone(),
                    AudioSelection {
                        object: input.object,
                        start,
                        end,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let config = spec.configuration;
        if compiled.steps.len() != 1 || compiled.steps[0].key != compiled.definition {
            let plan = super::audio_graph::AudioGraph::new(
                &compiled,
                usage,
                output_name,
                inputs,
                rounding,
                clipping,
                budget,
            )?;
            return self.start_audio_graph(request, plan);
        }
        let step = &compiled.steps[0];
        if step.implementation.artifact.is_some() || output_name != "out" {
            return Err(Error::ContractMismatch);
        }
        let inputs = inputs.into_values().collect::<Vec<_>>();
        if let Some(backend) =
            self.external_audio_backend(&step.implementation.id, &step.implementation.version)
        {
            return self.start_audio_backend(
                request,
                backend.clone(),
                super::BackendPlan {
                    authority: (usage, config),
                    kernel: backend.info(),
                    inputs,
                    format: *format,
                    rounding,
                    clipping,
                    parameters: step.parameters.clone(),
                    budget,
                },
            );
        }
        let (operation, _) = native_builtin(step)?;
        self.start_audio_plan(
            access,
            request,
            AudioRequest {
                inputs,
                operation,
                output: AudioOutput {
                    sample: format.sample,
                    rounding,
                    clipping,
                },
                budget,
            },
            Some((usage, config)),
        )
    }
}

pub(super) fn native_builtin(
    step: &tom_core::computation::Step,
) -> Result<(AudioOperation, AudioFormat)> {
    let Some(Port::NativeAudio { format }) = step.outputs.get("out") else {
        return Err(Error::ContractMismatch);
    };
    if step.outputs.len() != 1 || step.implementation.artifact.is_some() {
        return Err(Error::ContractMismatch);
    }
    let operation = AudioBuiltin::operation(&step.implementation.id, &step.parameters)?;
    let builtin = match operation {
        AudioOperation::Copy => AudioBuiltin::Copy,
        AudioOperation::Resample { .. } => return Err(Error::ContractMismatch),
        AudioOperation::Gain { .. } => AudioBuiltin::Gain,
        AudioOperation::Delay { .. } => AudioBuiltin::Delay,
        AudioOperation::OnePole { .. } => AudioBuiltin::OnePole,
        AudioOperation::Mix => AudioBuiltin::Mix,
    };
    let in_port = step
        .input_ports
        .values()
        .next()
        .ok_or(Error::ContractMismatch)?;
    let Port::NativeAudio {
        format: input_format,
    } = in_port
    else {
        return Err(Error::ContractMismatch);
    };
    let expected = builtin.definition(step.key, *input_format, *format)?;
    if step.implementation.version != "1"
        || expected.inputs != step.input_ports
        || expected.state != step.state
        || step.compare != Compare::Exact
        || format.rate != input_format.rate
    {
        return Err(Error::ContractMismatch);
    }
    Ok((operation, *format))
}
