use super::*;
use crate::computation::{
    self as c, ComputationRecord, ComputationRef, InputBinding, Outcome, Prepared, Request,
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Instant,
};
use tom_core::{
    AnnotationOwner, ContentMap, ContentRange, Evidence, Fact, MapLaw, PrecisionKind, Region, Role,
    TextOrigin, TextVersion,
};

#[derive(Default)]
pub(super) struct Runs(BTreeMap<String, Job>);
struct Job {
    worker: Option<JoinHandle<Result<Outcome>>>,
    finished: Option<Result<Outcome>>,
    cancel: Cancel,
    progress: Arc<AtomicUsize>,
    usage: Option<ComputationRef>,
    inputs: Vec<ObjectRef>,
    outputs: BTreeSet<String>,
    created: Instant,
}
impl Job {
    fn refresh(&mut self) {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.finished = Some(self.worker.take().unwrap().join().unwrap_or_else(|_| {
                Err(Error::invalid("computation worker stopped unexpectedly"))
            }));
        }
    }
    fn result(&mut self) -> Result<&Outcome> {
        self.refresh();
        match &self.finished {
            Some(Ok(outcome)) => Ok(outcome),
            Some(Err(e)) if e.code() == "cancelled" => Err(tom_media::Error::Cancelled.into()),
            Some(Err(e)) => Err(Error::invalid(e.to_string())),
            None => Err(Error::invalid("run is active")),
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Session {
    pub(super) fn computation_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
        cancel: &Cancel,
    ) -> Result<Value> {
        access.require(match op {
            "computation_get"
            | "computation_plan"
            | "computation_measure_plan"
            | "computation_builtin" => Access::Query,
            _ => Access::Full,
        })?;
        cancel.check()?;
        match op {
            "computation_builtin" => Ok(json!(
                val::<c::Native>(req, "native")?
                    .definition(val(req, "key")?, val(req, "format")?)?
            )),
            "computation_get" => Ok(json!(self.project.query().computation(val(req, "key")?))),
            "computation_import" => {
                let package = c::Package::read(File::open(read_path(
                    &self.resources,
                    field(req, "file")?,
                )?)?)?;
                self.import_computation_package(access, revision(req)?, package, cancel)
            }
            "computation_plan" => {
                let expected = revision(req)?;
                let current = self.project.query();
                if current.revision() != expected {
                    return Err(Error::Conflict);
                }
                let start = Instant::now();
                let compiled = current.compile_computation(val(req, "configuration")?, &|| {
                    cancel.check().map_err(|_| tom_core::Error::Cancelled)
                })?;
                Ok(
                    json!({"revision":expected,"compile_us":start.elapsed().as_micros(),"plan":compiled}),
                )
            }
            "computation_measure_plan" => {
                let expected = revision(req)?;
                let current = self.project.query();
                if current.revision() != expected {
                    return Err(Error::Conflict);
                }
                let config = val(req, "configuration")?;
                let count: usize = val(req, "samples")?;
                if !(1..=20).contains(&count) {
                    return Err(tom_core::Error::ResourceLimit.into());
                }
                let check = || cancel.check().map_err(|_| tom_core::Error::Cancelled);
                let warm = current.compile_computation(config, &check)?;
                let mut timings = Vec::with_capacity(count);
                for _ in 0..count {
                    let start = Instant::now();
                    let plan = current.compile_computation(config, &check)?;
                    timings.push(start.elapsed().as_nanos());
                    if plan.steps.len() != warm.steps.len() || plan.edges != warm.edges {
                        return Err(Error::Conflict);
                    }
                }
                Ok(
                    json!({"revision":expected,"nanoseconds":timings,"steps":warm.steps.len(),"edges":warm.edges}),
                )
            }
            "computation_export" => {
                let package = self.computation_package(access, val(req, "configuration")?)?;
                let path = output_path(&self.outputs, field(req, "file")?)?;
                let mut bytes = Vec::new();
                package.write(&mut bytes)?;
                c::write_bytes(&path, &bytes, cancel)?;
                Ok(json!({"bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))}))
            }
            "computation_start" => self.start_computation(req, cancel),
            "computation_status" => {
                let job = self.job(req)?;
                job.refresh();
                Ok(match &job.finished {
                    None => {
                        json!({"status":"running","completed_steps":job.progress.load(Ordering::Relaxed)})
                    }
                    Some(Ok(outcome)) => json!({"status":"completed","receipt":outcome.receipt}),
                    Some(Err(e)) => {
                        json!({"status":if e.code()=="cancelled"{"cancelled"}else{"failed"},"code":e.code(),"error":e.to_string()})
                    }
                })
            }
            "computation_cancel" => {
                let job = self.job(req)?;
                job.refresh();
                if job.finished.is_none() {
                    job.cancel.cancel();
                }
                Ok(json!({"requested":job.finished.is_none()}))
            }
            "computation_release" => {
                self.runs
                    .0
                    .remove(field(req, "run")?)
                    .ok_or_else(|| Error::invalid("run handle"))?;
                Ok(json!({"closed":true}))
            }
            "computation_output" => {
                let name = field(req, "port")?;
                let path = req
                    .get("file")
                    .map(|_| output_path(&self.outputs, field(req, "file")?))
                    .transpose()?;
                let job = self.job(req)?;
                if !job.outputs.contains(name) {
                    return Err(Error::Denied);
                }
                let outcome = job.result()?;
                let value = outcome
                    .outputs
                    .get(name)
                    .ok_or_else(|| Error::invalid("unknown output port"))?;
                if let Some(path) = path {
                    c::write_output(value, &path, cancel)?;
                    Ok(json!({"evidence":value.evidence(),"written":true}))
                } else if value.bytes() <= 131072 {
                    Ok(json!({"evidence":value.evidence(),"data":value}))
                } else {
                    Ok(json!({"evidence":value.evidence(),"file_required":true}))
                }
            }
            "computation_verify_output" => {
                let port = field(req, "port")?;
                let reference = match val(req, "reference")? {
                    InputBinding::Inline(data) => data,
                    InputBinding::File(input) => c::file_input(&self.resources, input, cancel)?,
                    InputBinding::Object(_) => {
                        return Err(Error::invalid("verify requires explicit reference data"));
                    }
                };
                let job = self.job(req)?;
                if !job.outputs.contains(port) {
                    return Err(Error::Denied);
                }
                let outcome = job.result()?;
                let actual = outcome
                    .outputs
                    .get(port)
                    .ok_or_else(|| Error::invalid("unknown output port"))?;
                actual.compare(&reference, &outcome.receipt.compare)?;
                Ok(json!({"verified":true,"output":actual.evidence()}))
            }
            "computation_commit_output" => self.fix_computation(req, cancel),
            "intelligence_record_analysis" => self.register_analysis(req, cancel),
            _ => Err(Error::invalid("computation operation")),
        }
    }

    pub fn import_computation_package(
        &mut self,
        access: Access,
        expected: Revision,
        package: c::Package,
        cancel: &Cancel,
    ) -> Result<Value> {
        access.require(Access::Full)?;
        package.validate()?;
        let issuer = self.project.issuer();
        let edits = package
            .definitions
            .into_iter()
            .map(ComputationRecord::Definition)
            .chain(
                package
                    .configurations
                    .into_iter()
                    .map(ComputationRecord::Configuration),
            )
            .map(|record| {
                if record.key().0.identity().issuer() == issuer {
                    Edit::RegisterComputation(Box::new(record))
                } else {
                    Edit::AdmitComputation(Box::new(record))
                }
            })
            .collect();
        let revision = self.project.import_verified(expected, edits, vec![], || {
            cancel.check().map_err(|_| tom_core::Error::Cancelled)
        })?;
        Ok(json!({"revision":revision}))
    }

    pub fn computation_package(&self, access: Access, key: ComputationRef) -> Result<c::Package> {
        access.require(Access::Read)?;
        let query = self.project.query();
        let Some(ComputationRecord::Configuration(config)) = query.computation(key) else {
            return Err(tom_core::Error::MissingReference.into());
        };
        fn collect(
            query: &tom_core::Query<'_>,
            key: ComputationRef,
            seen: &mut BTreeSet<ComputationRef>,
            all: &mut Vec<c::Definition>,
        ) -> Result<()> {
            if seen.insert(key) {
                let Some(ComputationRecord::Definition(def)) = query.computation(key) else {
                    return Err(tom_core::Error::MissingReference.into());
                };
                if let c::Body::Composite(graph) = &def.body {
                    for member in graph.members.values() {
                        collect(query, member.definition, seen, all)?;
                    }
                }
                all.push(def.clone());
            }
            Ok(())
        }
        let mut definitions = vec![];
        collect(
            &query,
            config.definition,
            &mut BTreeSet::new(),
            &mut definitions,
        )?;
        let native = definitions.iter().any(|def| {
            def.inputs
                .values()
                .chain(def.outputs.values())
                .any(|port| matches!(port, c::Port::NativeAudio { .. }))
        });
        Ok(c::Package {
            format: "tom.computation".into(),
            version: if native { 2 } else { 1 },
            definitions,
            configurations: vec![config.clone()],
        })
    }

    fn job(&mut self, req: &Value) -> Result<&mut Job> {
        self.runs
            .0
            .get_mut(field(req, "run")?)
            .ok_or_else(|| Error::invalid("run handle"))
    }

    fn start_computation(&mut self, req: &Value, cancel: &Cancel) -> Result<Value> {
        self.runs.0.retain(|_, run| {
            run.refresh();
            run.finished.is_none() || run.created.elapsed() < Duration::from_secs(600)
        });
        if self.runs.0.len() >= 4 {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        let expected = revision(req)?;
        let q = self.project.query();
        if q.revision() != expected {
            return Err(Error::Conflict);
        }
        let mut request: Request = val(req, "request")?;
        let use_key = req
            .get("usage")
            .map(|v| serde_json::from_value::<ComputationRef>(v.clone()))
            .transpose()?;
        let configuration;
        let mut selected = None;
        let mut time_scope = None;
        if let Some(key) = use_key {
            if req.get("configuration").is_some() || !request.inputs.is_empty() {
                return Err(Error::invalid("ambiguous Use inputs"));
            }
            let Some(ComputationRecord::Use(spec)) = q.computation(key) else {
                return Err(tom_core::Error::MissingReference.into());
            };
            configuration = spec.configuration;
            request.inputs = spec
                .inputs
                .iter()
                .map(|(n, v)| (n.clone(), InputBinding::Object(v.clone())))
                .collect();
            if let Some(at) = spec.at {
                request.options.origin = at.start();
                time_scope = Some(at);
            }
            selected = Some(spec.outputs.clone());
        } else {
            configuration = val(req, "configuration")?;
        }
        let compile_start = Instant::now();
        let compiled = q.compile_computation(configuration, &|| {
            cancel.check().map_err(|_| tom_core::Error::Cancelled)
        })?;
        let compile_us = compile_start.elapsed().as_micros();
        let grants = c::resources(&self.resources, &compiled, request.grants, cancel)?;
        let mut bound = vec![];
        let mut bytes = 0;
        let mut inputs = BTreeMap::new();
        if !request.inputs.keys().eq(compiled.inputs.keys()) {
            return Err(Error::invalid("required inputs do not match the plan"));
        }
        for (key, request) in request.inputs {
            let value = match request {
                InputBinding::Inline(value) => value,
                InputBinding::File(input) => c::file_input(&self.resources, input, cancel)?,
                InputBinding::Object(input) => {
                    bound.push(input.object);
                    let stored = q
                        .object(&input.object)
                        .ok_or(tom_core::Error::MissingReference)?;
                    compiled.inputs[&key].validate_object(stored, input.range.as_ref())?;
                    match stored {
                        ObjectVersion::Text(text) => {
                            let value = match input.range {
                                None => text.content()?,
                                Some(ContentRange::TextScalars { start, end }) => {
                                    text.select(start, end)?
                                }
                                _ => return Err(tom_core::Error::IncompatibleRange.into()),
                            };
                            c::Data::Text(Arc::from(value))
                        }
                        ObjectVersion::Audio(audio) => {
                            let (a, b) = match input.range {
                                None => (0, audio.pcm.frames),
                                Some(ContentRange::AudioSamples { start, end }) => (start, end),
                                _ => return Err(tom_core::Error::IncompatibleRange.into()),
                            };
                            let (provider, member, _) = self.bound(&input.object, cancel)?;
                            c::provider_audio(&provider, member, a, b, cancel)?
                        }
                        ObjectVersion::Visual(_) => {
                            let (provider, member, _) = self.bound(&input.object, cancel)?;
                            let (shape, pixels) = provider.linear_rgba25(member, cancel)?;
                            c::Data::Visual {
                                width: shape
                                    .width
                                    .try_into()
                                    .map_err(|_| tom_core::Error::ResourceLimit)?,
                                height: shape
                                    .height
                                    .try_into()
                                    .map_err(|_| tom_core::Error::ResourceLimit)?,
                                frames: Arc::new(pixels),
                                bounds: shape.boundaries,
                                color: "linear".into(),
                                alpha: "premultiplied".into(),
                            }
                        }
                        _ => {
                            return Err(Error::invalid(
                                "Object format requires an explicit conversion",
                            ));
                        }
                    }
                }
            };
            if let (Some(scope), c::Data::Audio { rate, samples }) = (time_scope, &value) {
                let length = Time::new(samples.len() as i64, i64::from(*rate))?;
                if scope.length()? != length {
                    return Err(tom_core::Error::IncompatibleRange.into());
                }
            }
            bytes += value.bytes();
            if bytes as u64 > c::MAX_BUFFER_BYTES {
                return Err(tom_core::Error::ResourceLimit.into());
            }
            inputs.insert(key, value);
        }
        let outputs = selected.unwrap_or_else(|| compiled.outputs.keys().cloned().collect());
        let implementations = self.computation_implementations(&compiled)?;
        let prepared = Prepared::new(
            compiled,
            inputs,
            grants,
            request.options,
            Some(expected),
            implementations,
            cancel,
        )?;
        let id = c::new_run_id()?;
        let cancel = cancel.clone();
        let progress = Arc::new(AtomicUsize::new(0));
        let worker_cancel = cancel.clone();
        let worker_progress = progress.clone();
        let worker_id = id.clone();
        let worker = std::thread::Builder::new()
            .name("tom-computation".into())
            .spawn(move || {
                prepared.run(worker_id, &worker_cancel, |done, _| {
                    worker_progress.store(done, Ordering::Relaxed);
                })
            })?;
        self.runs.0.insert(
            id.clone(),
            Job {
                worker: Some(worker),
                finished: None,
                cancel,
                progress,
                created: Instant::now(),
                usage: use_key,
                inputs: bound,
                outputs,
            },
        );
        Ok(json!({"run":id,"revision":expected,"compile_us":compile_us,"status":"starting"}))
    }

    fn computation_implementations(&self, compiled: &c::Compiled) -> Result<c::Implementations> {
        let mut registry = c::Implementations::default();
        let mut install = BTreeSet::new();
        for step in &compiled.steps {
            let i = &step.implementation;
            if let Some(resource) = &i.artifact {
                if !install.insert((i.id.clone(), i.version.clone(), resource.sha256.clone())) {
                    continue;
                }
                let ext = self
                    .catalog
                    .get(&(i.id.clone(), i.version.clone()))
                    .ok_or(Error::Denied)?;
                if ext.manifest.kind != "computation"
                    || ext.digest() != resource.sha256
                    || ext.manifest.format != "s16le-mono"
                {
                    return Err(Error::Denied);
                }
                let ext = std::sync::Mutex::new(ext.clone());
                registry.register(
                    &i.id,
                    &i.version,
                    &resource.sha256,
                    move |step, inputs, cancel| {
                        let ext = ext.lock().map_err(|_| Error::invalid("extension lock"))?;
                        let contract = ext.manifest.computation.as_ref().ok_or(Error::Denied)?;
                        let expected = match contract.comparison {
                            crate::PcmComparison::Exact => c::Compare::Exact,
                            crate::PcmComparison::AbsoluteSamples { tolerance } => {
                                c::Compare::AbsolutePcm16(tolerance)
                            }
                        };
                        if step.compare != expected {
                            return Err(Error::ContractMismatch);
                        }

                        let Some(c::Data::Audio { rate, samples }) = inputs.get("in") else {
                            return Err(Error::invalid("extension PCM input"));
                        };
                        if inputs.len() != 1
                            || step.outputs.len() != 1
                            || step.state != c::StateContract::Stateless
                            || !step.parameters.is_empty()
                            || samples.len() > ext.manifest.max_samples
                        {
                            return Err(Error::invalid("unsupported extension contract"));
                        }
                        let samples: Vec<_> = samples
                            .iter()
                            .map(|n| {
                                let value = *n * 32768.0;
                                if (-32768.0..=32767.0).contains(&value) && value.fract() == 0.0 {
                                    Ok(value as i16)
                                } else {
                                    Err(Error::invalid("extension requires exact S16LE samples"))
                                }
                            })
                            .collect::<Result<_>>()?;
                        let raw = ext.call_controlled(
                            "run",
                            json!({"rate":rate,"samples":samples}),
                            Duration::from_secs(5),
                            cancel,
                        )?;
                        let out: Value = serde_json::from_slice(&raw)?;
                        let pcm: Vec<i16> = val(&out, "samples")?;
                        if pcm.len() != samples.len() || val::<u32>(&out, "rate")? != *rate {
                            return Err(Error::invalid("extension output format"));
                        }
                        let samples =
                            Arc::new(pcm.into_iter().map(|s| f32::from(s) / 32768.0).collect());
                        Ok(BTreeMap::from([(
                            "out".into(),
                            c::Data::Audio {
                                rate: *rate,
                                samples,
                            },
                        )]))
                    },
                )?;
            }
        }
        Ok(registry)
    }

    fn fix_computation(&mut self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let expected = revision(req)?;
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        let port = field(req, "port")?;
        let key = req
            .get("key")
            .map(|v| serde_json::from_value::<ObjectRef>(v.clone()))
            .transpose()?
            .unwrap_or(self.project.new_object_ref()?);
        let (data, origin, run) = {
            let job = self.job(req)?;
            if !job.outputs.contains(port) {
                return Err(Error::Denied);
            }
            let sources = job.inputs.clone();
            let usage = job.usage;
            let outcome = job.result()?;
            let receipt = &outcome.receipt;
            let data = outcome
                .outputs
                .get(port)
                .ok_or_else(|| Error::invalid("output port"))?
                .clone();
            let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(receipt)?));
            let origin = Fact::ResultOrigin {
                result: key,
                definition: receipt.definition,
                configuration: receipt.configuration,
                usage,
                output: port.into(),
                run: receipt.id.clone(),
                receipt: digest.clone(),
                inputs: sources,
                evidence: Evidence {
                    actor: "tom.runtime".into(),
                    method: "explicit result publication".into(),
                    detail: digest,
                },
            };
            (data, origin, receipt.id.clone())
        };
        let mut published = None;
        let outcome = (|| {
            let (object, binding) = match &data {
                c::Data::Text(value) => {
                    if req.get("file").is_some() {
                        return Err(Error::invalid("Text fixation uses project Text storage"));
                    }
                    (
                        ObjectVersion::Text(TextVersion::new(
                            key,
                            value.clone(),
                            TextOrigin::Unspecified,
                        )?),
                        None,
                    )
                }
                _ => {
                    let path = output_path(&self.outputs, field(req, "file")?)?;
                    if !path.starts_with(&self.resources) {
                        return Err(Error::Denied);
                    }
                    match &data {
                        c::Data::Audio { rate, samples } => {
                            c::write_exact_pcm16(*rate, samples, &path, cancel)?
                        }
                        c::Data::Visual { .. } => c::write_output(&data, &path, cancel)?,
                        _ => unreachable!(),
                    }
                    published = Some(path.clone());
                    let provider = self.ffmpeg.bind(&path, None, cancel)?;
                    let member = Member {
                        stream: 0,
                        channel: matches!(data, c::Data::Audio { .. }).then_some(0),
                    };
                    let actual = provider.identity(member, cancel)?;
                    let resource = Self::resource_name(&provider, member);
                    let hash = digest(&actual.digest)?;
                    let object = match actual.format {
                        Format::Audio(audio) => {
                            if c::provider_audio(&provider, member, 0, audio.samples, cancel)?
                                .evidence()
                                .sha256
                                != data.evidence().sha256
                            {
                                return Err(tom_media::Error::Replaced.into());
                            }
                            ObjectVersion::Audio(AudioVersion {
                                key,
                                resource,
                                pcm: Pcm {
                                    sample_rate: audio.rate,
                                    frames: audio.samples,
                                },
                                sha256: hash,
                            })
                        }
                        Format::Visual(visual) => {
                            let (_, bytes) = provider.linear_rgba25(member, cancel)?;
                            if format!("{:x}", Sha256::digest(bytes)) != data.evidence().sha256 {
                                return Err(tom_media::Error::Replaced.into());
                            }
                            ObjectVersion::Visual(VisualVersion {
                                key,
                                resource,
                                width: visual.width,
                                height: visual.height,
                                boundaries: visual.boundaries,
                                sha256: hash,
                            })
                        }
                    };
                    (object, Some(Self::media_binding(path, &provider, member)))
                }
            };
            let id = format!("run:{run}:{port}:{key}");
            let edits = vec![
                Edit::RegisterObject(object),
                Edit::PutFact {
                    id: id.clone(),
                    fact: Box::new(origin),
                },
            ];
            let bindings = binding.into_iter().map(|b| (key, b)).collect();
            let rev = self
                .project
                .import_verified(expected, edits, bindings, || {
                    cancel.check().map_err(|_| tom_core::Error::Cancelled)
                })?;
            Ok(json!({"key":key,"revision":rev,"fact":id}))
        })();
        if outcome.is_err()
            && let Some(path) = published
        {
            fs::remove_file(path)?;
        }
        outcome
    }

    fn register_analysis(&mut self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let expected = revision(req)?;
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        let input: &Value = req
            .get("analysis")
            .ok_or_else(|| Error::invalid("analysis request"))?;
        let object: ObjectRef = val(input, "key")?;
        let offset: u64 = val(input, "start")?;
        let generated = self.intelligence(input, cancel)?;
        let result = &generated["result"];
        let receipt = &generated["receipt"];
        let delta = field(receipt, "output_sha256")?;
        let capability = field(receipt, "capability")?;
        let text = field(result, "text")?;
        let actor = Evidence {
            actor: capability.into(),
            method: "asr-segment".into(),
            detail: delta.into(),
        };
        let key = req
            .get("text_key")
            .map(|val| serde_json::from_value(val.clone()))
            .transpose()?
            .unwrap_or(self.project.new_object_ref()?);
        let mut edits = vec![Edit::RegisterObject(ObjectVersion::Text(TextVersion::new(
            key,
            text,
            TextOrigin::External {
                capability: capability.into(),
                receipt: delta.into(),
            },
        )?))];
        let base = format!("analysis:{key}");
        edits.push(Edit::PutFact {
            id: format!("{base}:origin"),
            fact: Box::new(Fact::Provenance {
                inputs: vec![Role {
                    object,
                    role: "in.audio".into(),
                }],
                outputs: vec![Role {
                    object: key,
                    role: "out.transcript".into(),
                }],
                evidence: actor.clone(),
            }),
        });
        edits.push(Edit::PutFact {
            id: format!("{base}:receipt"),
            fact: Box::new(Fact::Annotation {
                owner: AnnotationOwner::Object(key),
                schema: "tom.intelligence.receipt/1".into(),
                value: serde_json::to_string(
                    &json!({"receipt":receipt,"coverage":generated["coverage"]}),
                )?,
                evidence: actor.clone(),
            }),
        });
        let segments = result["segments"]
            .as_array()
            .ok_or_else(|| Error::invalid("ASR segments"))?;
        if field(receipt, "precision")? != "Segment" {
            return Err(Error::invalid(
                "adapter did not declare the segment contract",
            ));
        }
        let mut cursor = 0;
        for (i, segment) in segments.iter().enumerate() {
            let words = field(segment, "text")?;
            let from = cursor
                + text[cursor..]
                    .find(words)
                    .ok_or_else(|| Error::invalid("segment lacks text correspondence"))?;
            let to = from + words.len();
            cursor = to;
            let point = |name| -> Result<u64> {
                offset
                    .checked_add(val::<u64>(segment, name)?)
                    .ok_or(tom_core::Error::Overflow.into())
            };
            edits.push(Edit::PutFact {
                id: format!("{base}:segment-{i}"),
                fact: Box::new(Fact::ContentMap(ContentMap {
                    source: Region {
                        object: key,
                        range: ContentRange::TextScalars {
                            start: text[..from].chars().count() as u32,
                            end: text[..to].chars().count() as u32,
                        },
                    },
                    target: Region {
                        object,
                        range: ContentRange::AudioSamples {
                            start: point("start")?,
                            end: point("end")?,
                        },
                    },
                    precision: PrecisionKind::Segment,
                    law: MapLaw::Whole,
                    evidence: actor.clone(),
                })),
            });
        }
        let revision = self.project.import_verified(expected, edits, vec![], || {
            cancel.check().map_err(|_| tom_core::Error::Cancelled)
        })?;
        Ok(json!({"revision":revision,"key":key,"origin":format!("{base}:origin"),"run":generated}))
    }
}
