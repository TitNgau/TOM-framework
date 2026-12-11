//! Snapshot-backed streaming configurations and an exchange manifest.
use crate::{
    Access, Error, Result, Session,
    production::{JobStatus, StreamExport},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tom_core::{
    ContentRange, Edit, ObjectRef, Revision, Span,
    computation::{
        ComputationRecord, ComputationRef, ObjectInput, StreamDefinition, StreamingComputation,
    },
    original::{OriginalMedia, OriginalSignal},
};
use tom_media::production::pipeline::{Program, frames_to_time};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramBindings {
    pub program: Program,
    pub inputs: Vec<ObjectRef>,
    pub previous: Option<ComputationRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramRun {
    pub expected: Revision,
    pub computation: ComputationRef,
    pub file: String,
    pub max_bytes: u64,
    pub deadline_ms: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSignature {
    pub container_sha256: [u8; 32],
    pub stream: u32,
    pub channel: Option<u32>,
    pub interpretation: OriginalSignal,
}

impl From<&OriginalMedia> for SourceSignature {
    fn from(media: &OriginalMedia) -> Self {
        Self {
            container_sha256: media.evidence.container_sha256,
            stream: media.evidence.stream.stream,
            channel: media.evidence.channel,
            interpretation: media.signal.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramManifest {
    pub format: String,
    pub definition: StreamDefinition,
    pub program: Program,
    pub sources: Vec<SourceSignature>,
}

fn input(
    media: &[&OriginalMedia],
    slot: usize,
    range: Option<ContentRange>,
) -> Result<ObjectInput> {
    let object = media
        .get(slot)
        .ok_or_else(|| Error::invalid("stream input slot"))?
        .key;
    Ok(ObjectInput { object, range })
}

fn uses(program: &Program, media: &[&OriginalMedia]) -> Result<Vec<ObjectInput>> {
    match program {
        Program::Audio(mix) => mix
            .clips
            .iter()
            .map(|clip| {
                let end = clip
                    .sample
                    .checked_add(clip.extent)
                    .ok_or(tom_media::Error::Limit)?;
                input(
                    media,
                    clip.input,
                    Some(ContentRange::AudioSamples {
                        start: clip.sample,
                        end,
                    }),
                )
            })
            .collect(),
        Program::AudioFile(plan) => {
            let end = plan
                .sample
                .checked_add(plan.extent)
                .ok_or(tom_media::Error::Limit)?;
            Ok(vec![input(
                media,
                plan.input,
                Some(ContentRange::AudioSamples {
                    start: plan.sample,
                    end,
                }),
            )?])
        }
        Program::Video(video) => {
            let mut uses = Vec::with_capacity(video.layers.len() + 1);
            for layer in &video.layers {
                let object = media
                    .get(layer.input)
                    .ok_or_else(|| Error::invalid("visual input slot"))?;
                let OriginalSignal::Visual(signal) = &object.signal else {
                    return Err(Error::invalid("expected Visual"));
                };
                let range = if signal.duration.is_some() {
                    let length = layer
                        .end_frame
                        .checked_sub(layer.start_frame)
                        .ok_or(tom_media::Error::Limit)?;
                    let end = layer
                        .source
                        .checked_add(frames_to_time(length, video.rate)?)?;
                    Some(ContentRange::VisualTime(Span::new(layer.source, end)?))
                } else {
                    Some(ContentRange::VisualFrames { start: 0, end: 1 })
                };
                uses.push(input(media, layer.input, range)?);
            }
            if let Some(audio) = video.audio {
                // The configuration declares the exact temporal cut and stream-channel policy.
                uses.push(input(media, audio.input, None)?);
            }
            Ok(uses)
        }
        Program::Adapter(plan) => plan
            .uses
            .iter()
            .map(|slot| input(media, slot.input, slot.range.clone()))
            .collect(),
    }
}

impl Session {
    pub fn save_stream_program(
        &mut self,
        access: Access,
        expected: Revision,
        bindings: ProgramBindings,
    ) -> Result<StreamingComputation> {
        access.require(Access::Full)?;
        if expected != self.project.query().revision() {
            return Err(Error::Conflict);
        }
        let media = bindings
            .inputs
            .iter()
            .map(|key| self.original_media(access, *key))
            .collect::<Result<Vec<_>>>()?;
        self.validate_stream_program(&bindings.program, &media)?;
        let use_inputs = uses(&bindings.program, &media)?;
        let key = if let Some(previous) = bindings.previous {
            self.stream_program(access, previous)?;
            ComputationRef(
                previous.0.identity().at(previous
                    .0
                    .version()
                    .checked_add(1)
                    .ok_or(tom_media::Error::Limit)?)?,
            )
        } else {
            ComputationRef(self.project.new_object_ref()?)
        };
        let configuration = serde_json::to_string(&bindings)?;
        if configuration.len() as u64 > self.production.policy.max_index_bytes {
            return Err(tom_media::Error::Limit.into());
        }
        let record = StreamingComputation {
            key,
            definition: self.production.executor.definition(),
            configuration_sha256: format!("{:x}", Sha256::digest(configuration.as_bytes())),
            configuration,
            use_inputs,
        };
        self.project.commit(
            expected,
            [Edit::RegisterComputation(Box::new(
                ComputationRecord::Streaming(Box::new(record.clone())),
            ))],
        )?;
        Ok(record)
    }

    pub fn stream_program(
        &self,
        access: Access,
        key: ComputationRef,
    ) -> Result<&StreamingComputation> {
        access.require(Access::Query)?;
        let Some(ComputationRecord::Streaming(program)) = self.project.query().computation(key)
        else {
            return Err(tom_core::Error::MissingReference.into());
        };
        if program.definition != self.production.executor.definition() {
            return Err(Error::ContractMismatch);
        }
        Ok(program)
    }

    pub fn export_stream_program(
        &self,
        access: Access,
        key: ComputationRef,
    ) -> Result<ProgramManifest> {
        let record = self.stream_program(access, key)?;
        let bindings: ProgramBindings = serde_json::from_str(&record.configuration)?;
        let sources = bindings
            .inputs
            .iter()
            .map(|key| self.original_media(access, *key).map(SourceSignature::from))
            .collect::<Result<_>>()?;
        Ok(ProgramManifest {
            format: self.production.executor.definition().configuration_schema,
            definition: self.production.executor.definition(),
            program: bindings.program,
            sources,
        })
    }

    pub fn import_stream_program(
        &mut self,
        access: Access,
        expected: Revision,
        manifest: ProgramManifest,
        inputs: Vec<ObjectRef>,
    ) -> Result<StreamingComputation> {
        access.require(Access::Full)?;
        if manifest.format != self.production.executor.definition().configuration_schema
            || manifest.definition != self.production.executor.definition()
            || manifest.sources.len() != inputs.len()
        {
            return Err(Error::ContractMismatch);
        }
        for (key, signature) in inputs.iter().zip(manifest.sources) {
            if signature != SourceSignature::from(self.original_media(access, *key)?) {
                return Err(Error::ContractMismatch);
            }
        }
        self.save_stream_program(
            access,
            expected,
            ProgramBindings {
                program: manifest.program,
                inputs,
                previous: None,
            },
        )
    }

    pub fn run_stream_program(
        &mut self,
        access: Access,
        request: &str,
        run: ProgramRun,
    ) -> Result<JobStatus> {
        access.require(Access::Full)?;
        let record = self.stream_program(access, run.computation)?;
        let bindings: ProgramBindings = serde_json::from_str(&record.configuration)?;
        let media = bindings
            .inputs
            .iter()
            .map(|key| self.original_media(access, *key))
            .collect::<Result<Vec<_>>>()?;
        self.validate_stream_program(&bindings.program, &media)?;
        if record.use_inputs != uses(&bindings.program, &media)? {
            return Err(Error::ContractMismatch);
        }
        self.start_stream_export(
            access,
            request,
            StreamExport {
                expected: run.expected,
                program: bindings.program,
                inputs: bindings.inputs,
                file: run.file,
                max_bytes: run.max_bytes,
                deadline_ms: run.deadline_ms,
            },
        )
    }

    fn validate_stream_program(&self, program: &Program, media: &[&OriginalMedia]) -> Result<()> {
        let occurrences = match program {
            Program::Audio(mix) => mix.clips.len(),
            Program::AudioFile(_) => 1,
            Program::Video(video) => video.layers.len() + usize::from(video.audio.is_some()),
            Program::Adapter(plan) => plan.uses.len(),
        };
        if media.len() > self.production.policy.max_inputs_per_worker
            || occurrences > self.production.policy.max_inputs_per_worker
        {
            return Err(tom_media::Error::Limit.into());
        }
        self.production
            .executor
            .validate(program, media, self.production.policy)
    }

    pub(crate) fn production_program_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
    ) -> Result<Value> {
        use crate::{
            protocol::field,
            session::{revision, val},
        };
        match op {
            "production_save_program" => Ok(json!(self.save_stream_program(
                access,
                revision(req)?,
                val(req, "spec")?
            )?)),
            "production_program" => Ok(json!(
                self.stream_program(access, val(req, "computation")?)?
            )),
            "production_export_program" => Ok(json!(
                self.export_stream_program(access, val(req, "computation")?)?
            )),
            "production_import_program" => Ok(json!(self.import_stream_program(
                access,
                revision(req)?,
                val(req, "manifest")?,
                val(req, "inputs")?
            )?)),
            "production_run_program" => Ok(json!(self.run_stream_program(
                access,
                field(req, "request")?,
                val(req, "spec")?
            )?)),
            _ => Err(Error::invalid("production operation")),
        }
    }
}
