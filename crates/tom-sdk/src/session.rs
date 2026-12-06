use crate::{
    ComputationContract, Error, Result,
    capability::{COVERAGE, Coverage, IntelligenceResult},
    exchange::{self, field, token},
    extension::Extension,
    graph,
    visual::{Component, Instance, Layer, MAX_BATCH_BYTES, MAX_OUTPUT_FRAMES, OverlayBatch},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component as PathComponent, Path, PathBuf},
    time::Duration,
};
use tom_core::{
    AudioVersion, Description, DescriptionScope, Edit, Model, ObjectRef, OpenProperty, Pcm,
    PropertyRef, Revision, Span, Time, VisualVersion,
};
use tom_local::{MediaBinding, Project};
use tom_media::{
    AudioUse, BoundFile, Cancel, Composition, Ffmpeg, Format, Identity, Member, Provider,
    RgbaOverlay, VisualUse,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Query,
    Read,
    Full,
}
impl Access {
    pub(crate) fn require(self, needed: Self) -> Result<()> {
        if needed == Self::Query
            || self == Self::Full
            || (needed == Self::Read && self == Self::Read)
        {
            Ok(())
        } else {
            Err(Error::Denied)
        }
    }
}

pub struct Session {
    project: Project,
    resources: PathBuf,
    outputs: PathBuf,
    extensions: PathBuf,
    ffmpeg: Ffmpeg,
    catalog: BTreeMap<(String, String), Extension>,
    #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) device: crate::device_service::DeviceService,
}

fn val<T: DeserializeOwned>(v: &Value, k: &str) -> Result<T> {
    Ok(serde_json::from_value(
        v.get(k).ok_or_else(|| Error::invalid(k))?.clone(),
    )?)
}
fn revision(v: &Value) -> Result<Revision> {
    Ok(field(v, "expected")?.parse()?)
}
fn member(v: &Value) -> Result<Member> {
    val(v, "member")
}
fn path_component(s: &str) -> Result<&Path> {
    let p = Path::new(s);
    if s.is_empty()
        || !p
            .components()
            .all(|c| matches!(c, PathComponent::Normal(_)))
    {
        return Err(Error::Denied);
    }
    Ok(p)
}
pub(crate) fn read_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = root.join(path_component(relative)?).canonicalize()?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(Error::Denied);
    }
    Ok(path)
}
fn output_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = root.join(path_component(relative)?);
    let dir = path.parent().ok_or(Error::Denied)?.canonicalize()?;
    if !dir.starts_with(root) {
        return Err(Error::Denied);
    }
    Ok(dir.join(path.file_name().ok_or(Error::Denied)?))
}
fn digest(hex: &str) -> Result<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::invalid("media hash"));
    }
    let mut hash = [0; 32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| Error::invalid("media hash"))?;
    }
    Ok(hash)
}

impl Session {
    pub fn open(
        project: Project,
        resources: &Path,
        outputs: &Path,
        extensions: &Path,
    ) -> Result<Self> {
        let check = |path: &Path| -> Result<PathBuf> {
            let path = path.canonicalize()?;
            if !path.is_dir() {
                return Err(Error::Denied);
            }
            Ok(path)
        };
        Ok(Self {
            project,
            resources: check(resources)?,
            outputs: check(outputs)?,
            extensions: check(extensions)?,
            ffmpeg: Ffmpeg::default(),
            catalog: BTreeMap::new(),
            #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
            device: Default::default(),
        })
    }

    /// Resolve a verified mono WAVE source for one explicit authority revision.
    /// The returned Source owns its private media copy without retaining a Model borrow.
    pub fn continuous_wave(
        &self,
        access: Access,
        expected: Revision,
        key: &ObjectRef,
        cancel: &Cancel,
    ) -> Result<tom_media::continuous::BoundWave> {
        access.require(Access::Read)?;
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        let (bound, member, _) = self.bound(key, cancel)?;
        Ok(bound.into_continuous_wave(member, cancel)?)
    }

    #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn device_resource(&self, name: &str) -> Result<PathBuf> {
        read_path(&self.resources, name)
    }

    pub fn call(&mut self, access: Access, req: &Value) -> Result<Value> {
        self.call_with_cancel(access, req, &Cancel::default())
    }

    pub fn call_with_cancel(
        &mut self,
        access: Access,
        req: &Value,
        cancel: &Cancel,
    ) -> Result<Value> {
        let op = field(req, "op")?;
        #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
        if op.starts_with("device_") {
            return self.device_call(access, op, req, cancel);
        }
        let required = match op {
            "revision"
            | "query"
            | "discover"
            | "analysis_usage"
            | "project_description"
            | "project_prompt"
            | "preview_exchange" => Access::Query,
            "inspect" | "samples" | "export_exchange" | "read_extension" | "run" => Access::Read,
            "intelligence" | "assess_analysis" | "compute" | "verify_computation" => Access::Read,
            "attach" | "rebind" | "edit" | "save" | "undo" | "redo" | "register"
            | "import_exchange" | "render" | "visual_frames" | "write_exchange" => Access::Full,
            _ => return Err(Error::invalid("operation")),
        };
        access.require(required)?;
        cancel.check()?;
        match op {
            "revision" => Ok(
                json!({"revision":self.project.query().revision(),"history":self.project.history_depth()}),
            ),
            "query" => self.query(req),
            "discover" => Ok(self.discover()),
            "analysis_usage" => {
                let attempts: Vec<_> = self.catalog.values().filter(|e|e.manifest.kind=="intelligence")
                    .map(|e|json!({"id":e.manifest.id,"version":e.manifest.version,"attempts":e.attempts.get()})).collect();
                let total = self.catalog.values().map(|e| e.attempts.get()).sum::<u64>();
                Ok(json!({"attempts":total,"capabilities":attempts}))
            }
            "inspect" => {
                let b = self.bind_path(field(req, "file")?, cancel)?;
                let m = b.members();
                Ok(json!({"container":b.container_sha256(),"members":m}))
            }
            "attach" | "rebind" => self.attach(req, op == "rebind", cancel),
            "edit" => {
                let mut edits: Vec<Edit> = val(req, "edits")?;
                // Exchange and verified media registration have separate permission and validation paths.
                if edits.iter().any(|e| {
                    matches!(
                        e,
                        Edit::RegisterOpenProperty(_)
                            | Edit::RegisterAudio(_)
                            | Edit::RegisterVisual(_)
                    )
                }) {
                    return Err(Error::Denied);
                }
                for edit in &mut edits {
                    if let Edit::RegisterOwnedProperty(p) = edit {
                        if !token(&p.property.representation) {
                            return Err(Error::invalid("owned property type"));
                        }
                        p.property.value =
                            serde_json::to_string(&exchange::parse_value(&p.property.value)?)?;
                    }
                }
                let r = self.project.commit(revision(req)?, edits)?;
                Ok(json!({"revision":r}))
            }
            "save" => Ok(json!({"saved":self.project.save()?})),
            "redo" => Ok(json!({"revision":self.project.redo(revision(req)?)?})),
            "undo" => Ok(json!({"revision":self.project.undo(revision(req)?)?})),
            "samples" => self.samples(req, cancel),
            "register" => self.register(req),
            "read_extension" => self.ext_resource(req),
            "run" => self.run(req, cancel),
            "intelligence" => self.intelligence(req, cancel),
            "assess_analysis" => self.assess_analysis(req, cancel),
            "compute" | "verify_computation" => {
                self.compute(req, cancel, op == "verify_computation")
            }
            "preview_exchange" | "import_exchange" => {
                self.import(req, op == "import_exchange", cancel, access)
            }
            "export_exchange" => self.export(req, cancel),
            "write_exchange" => {
                let v = self.export(req, cancel)?;
                let path = output_path(&self.outputs, field(req, "file")?)?;
                let payload = v["document"]
                    .as_str()
                    .ok_or_else(|| Error::invalid("document"))?;
                write_new(&path, payload.as_bytes())?;
                Ok(json!({"revision":v["revision"]}))
            }
            "project_description" => {
                let query = self.project.query();
                let id = exchange::key(&req["record"])?;
                let rid = relation_id(&id);
                let overlap = query.overlap(&rid, field(req, "use")?)?;
                Ok(
                    json!({"overlap":overlap.map(|(a,b)|[exchange::range_json(a),exchange::range_json(b)]),"revision":query.revision()}),
                )
            }
            "project_prompt" => {
                let q = self.project.query();
                let result = q.project_prompt(
                    field(req, "relation")?,
                    &val(req, "prompt")?,
                    field(req, "use")?,
                    val(req, "precision")?,
                )?;
                Ok(
                    json!({"overlap":result.map(|(a,b)|[exchange::range_json(a),exchange::range_json(b)]),"revision":q.revision()}),
                )
            }
            "visual_frames" => self.visual_frames(req, cancel),
            "render" => self.render(req, cancel),
            _ => unreachable!(),
        }
    }

    fn query(&self, req: &Value) -> Result<Value> {
        let q = self.project.query();
        match field(req, "kind")? {
            "use" => Ok(json!(q.usage(field(req, "id")?))),
            "description" => Ok(json!(q.description(field(req, "id")?))),
            "object" => {
                let key = val(req, "key")?;
                Ok(json!({"audio":q.audio(&key),"visual":q.visual(&key)}))
            }
            "property" => Ok(json!(q.property(&val(req, "key")?))),
            "prompt" => Ok(json!(q.prompt(&val(req, "key")?))),
            "prompts" => Ok(json!(q.prompts().collect::<Vec<_>>())),
            "text_anchor" => Ok(json!(q.text(&val(req, "anchor")?)?)),
            "owned_property" => {
                let key: PropertyRef = val(req, "key")?;
                Ok(json!(q.owned_properties().find(|p| p.property.key == key)))
            }
            "relations" => Ok(json!(q.semantic_relations().collect::<Vec<_>>())),
            "open" => Ok(json!(
                q.open_properties()
                    .filter(|p| p.representation == exchange::REPRESENTATION)
                    .collect::<Vec<_>>()
            )),
            _ => Err(Error::invalid("query kind")),
        }
    }
    fn bind_path(&self, file: &str, cancel: &Cancel) -> Result<BoundFile> {
        Ok(self
            .ffmpeg
            .bind(&read_path(&self.resources, file)?, None, cancel)?)
    }
    fn attach(&mut self, req: &Value, rebind: bool, cancel: &Cancel) -> Result<Value> {
        let path = read_path(&self.resources, field(req, "file")?)?;
        let member = member(req)?;
        let key: ObjectRef = val(req, "key")?;
        let p = self.ffmpeg.bind(&path, None, cancel)?;
        let i = p.identity(member, cancel)?;
        let expected = revision(req)?;
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        let container = p.container_sha256().to_owned();
        if rebind {
            self.check_identity(&key, &i)?;
        } else {
            let resource = format!("sha256:{container}:{}:{:?}", member.stream, member.channel);
            let sha256 = digest(&i.digest)?;
            let edit = match &i.format {
                Format::Audio(a) => Edit::RegisterAudio(AudioVersion {
                    key: key.clone(),
                    resource,
                    pcm: Pcm {
                        sample_rate: a.rate,
                        frames: a.samples,
                    },
                    sha256,
                }),
                Format::Visual(v) => Edit::RegisterVisual(VisualVersion {
                    key: key.clone(),
                    resource,
                    width: v.width,
                    height: v.height,
                    boundaries: v.boundaries.clone(),
                    sha256,
                }),
            };
            self.project.commit(expected, [edit])?;
        }
        self.project.bind_verified(
            key,
            MediaBinding {
                path,
                container_sha256: container,
                stream: member.stream,
                channel: member.channel,
            },
        )?;
        Ok(json!({"identity":exchange::media_json(&i),"revision":self.project.query().revision()}))
    }
    fn check_identity(&self, key: &ObjectRef, i: &Identity) -> Result<()> {
        let q = self.project.query();
        let sha = digest(&i.digest)?;
        let matches = match &i.format {
            Format::Audio(a) => q.audio(key).is_some_and(|stored| {
                stored.sha256 == sha
                    && stored.pcm.sample_rate == a.rate
                    && stored.pcm.frames == a.samples
            }),
            Format::Visual(v) => q.visual(key).is_some_and(|stored| {
                stored.sha256 == sha
                    && stored.width == v.width
                    && stored.height == v.height
                    && stored.boundaries == v.boundaries
            }),
        };
        if !matches {
            return Err(tom_media::Error::Replaced.into());
        }
        Ok(())
    }
    fn bound(&self, key: &ObjectRef, c: &Cancel) -> Result<(BoundFile, Member, Identity)> {
        let binding = self
            .project
            .media_binding(key)
            .ok_or_else(|| Error::invalid("resource binding missing"))?;
        let actual = binding.path.canonicalize()?;
        if !actual.starts_with(&self.resources) || !actual.is_file() {
            return Err(Error::Denied);
        }
        let port = self
            .ffmpeg
            .bind(&actual, Some(&binding.container_sha256), c)?;
        let member = Member {
            stream: binding.stream,
            channel: binding.channel,
        };
        let i = port.identity(member, c)?;
        self.check_identity(key, &i)?;
        Ok((port, member, i))
    }
    fn samples(&self, req: &Value, c: &Cancel) -> Result<Value> {
        let key = val(req, "key")?;
        let (p, member, id) = self.bound(&key, c)?;
        let Format::Audio(a) = id.format else {
            return Err(Error::invalid("audio required"));
        };
        let start: u64 = val(req, "start")?;
        let end: u64 = val(req, "end")?;
        let mut out = zeros(start, end, 65536)?;
        let mut stream = p.audio(member, start..end, a.rate, c)?;
        let mut pos = 0;
        while pos < out.len() {
            let count = stream.read(&mut out[pos..])?;
            if count == 0 {
                return Err(Error::invalid("short read"));
            }
            pos += count;
        }
        Ok(json!({"rate":a.rate,"samples":out}))
    }
    fn discover(&self) -> Value {
        let extra=self.catalog.values().map(|e|json!({
            "manifest":e.manifest,"sha256":e.digest(),"input":e.manifest.format,
            "output":match e.manifest.kind.as_str() {"resource" | "computation" => "s16le-mono", "intelligence" => "expression-segments", "visual"=>"rgba8-srgb", _ => "open-property"},
            "execution":"trusted-local-one-shot","role":match e.manifest.kind.as_str() {"resource"=>"resource-adapter","computation"=>"computation","intelligence"=>"external-intelligence","visual"=>"code-visual",_=>"legacy-operation"},"permissions":["register",if e.manifest.kind=="resource"{"resource"}else{"execute"}],
            "errors":["invalid","failed"],"timeout_ms":5000
        })).collect::<Vec<_>>();
        json!({"protocol":"1","builtin":[{"id":"tom.ffmpeg","version":"1","kind":"resource","role":"resource-adapter","output":["s16le-mono","rgb24"]},
            {"id":"tom.gain","version":"1","kind":"operation","role":"computation","computation":ComputationContract::gain(),"input":"s16le-mono","output":"s16le-mono","gain_milli":[-8000,8000],"max_samples":65536}],
            "extensions":extra})
    }
    fn register(&mut self, req: &Value) -> Result<Value> {
        let extension = Extension::inspect(read_path(&self.extensions, field(req, "program")?)?)?;
        let key = (
            extension.manifest.id.clone(),
            extension.manifest.version.clone(),
        );
        if self.catalog.contains_key(&key) {
            return Err(Error::Conflict);
        }
        let ret = json!(extension.manifest);
        self.catalog.insert(key, extension);
        Ok(ret)
    }
    fn capability(&self, req: &Value, kind: &str) -> Result<&Extension> {
        let key = (
            field(req, "id")?.to_owned(),
            field(req, "version")?.to_owned(),
        );
        let e = self
            .catalog
            .get(&key)
            .ok_or_else(|| Error::invalid("capability or version not registered"))?;
        if e.manifest.kind != kind {
            return Err(Error::invalid("capability kind"));
        }
        Ok(e)
    }
    fn ext_resource(&self, req: &Value) -> Result<Value> {
        let e = self.capability(req, "resource")?;
        let path = read_path(&self.resources, field(req, "file")?)?;
        if path.extension().and_then(|e| e.to_str()) != Some(&e.manifest.format) {
            return Err(Error::invalid("resource format"));
        }
        let mut raw = Vec::new();
        File::open(path)?.take(262145).read_to_end(&mut raw)?;
        if raw.len() > 262144 {
            return Err(Error::invalid("resource limit"));
        }
        let data: Value = serde_json::from_slice(&e.call("read", json!({"bytes":raw}))?)?;
        let rate: u32 = val(&data, "rate")?;
        let samples: Vec<i16> = val(&data, "samples")?;
        if !(8000..=192000).contains(&rate)
            || samples.is_empty()
            || samples.len() > e.manifest.max_samples
        {
            return Err(Error::invalid("resource response"));
        }
        let mut hash = Sha256::new();
        for x in &samples {
            hash.update(x.to_le_bytes());
        }
        Ok(json!({"rate":rate,"samples":samples,"sha256":format!("{:x}",hash.finalize())}))
    }
    fn run(&self, req: &Value, c: &Cancel) -> Result<Value> {
        let builtin = field(req, "id")? == "tom.gain" && field(req, "version")? == "1";
        if builtin {
            return self.compute(req, c, false);
        }
        let extension = self.capability(req, "operation")?;
        let start: u64 = val(req, "start")?;
        let end: u64 = val(req, "end")?;
        zeros(start, end, extension.manifest.max_samples)?;
        let data = self.samples(req, c)?;
        let bytes = extension.call("run", data)?;
        let s = std::str::from_utf8(&bytes).map_err(|_| Error::invalid("extension UTF-8"))?;
        let out = exchange::parse_value(s)?;
        if !token(field(&out, "type")?) || out.get("payload").is_none() {
            return Err(Error::invalid("descriptor response"));
        }
        Ok(out)
    }

    fn audio_input(&self, req: &Value, limit: usize, cancel: &Cancel) -> Result<(u32, Vec<i16>)> {
        let data = if req.get("key").is_some() {
            if req.get("pcm").is_some() {
                return Err(Error::invalid("choose one media input"));
            }
            let start = val(req, "start")?;
            let end = val(req, "end")?;
            zeros(start, end, limit)?;
            self.samples(req, cancel)?
        } else {
            req.get("pcm")
                .ok_or_else(|| Error::invalid("media input"))?
                .clone()
        };
        let rate = val(&data, "rate")?;
        let samples: Vec<i16> = val(&data, "samples")?;
        if !(8000..=192000).contains(&rate) || samples.is_empty() || samples.len() > limit {
            return Err(Error::invalid("finite PCM format or budget"));
        }
        Ok((rate, samples))
    }

    fn intelligence(&self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let e = self.capability(req, "intelligence")?;
        let (rate, samples) = self.audio_input(req, e.manifest.max_samples, cancel)?;
        let count = samples.len();
        if e.manifest.analysis.as_ref().is_some_and(|m| m.rate != rate) {
            return Err(Error::invalid(
                "analysis input rate differs from capability",
            ));
        }
        let mut digest = Sha256::new();
        for s in &samples {
            digest.update(s.to_le_bytes());
        }
        let input_sha256 = format!("{:x}", digest.finalize());
        let parameters = req.get("parameters").cloned().unwrap_or_else(|| json!({}));
        if !parameters.is_object() {
            return Err(Error::invalid("parameters"));
        }
        let timeout = deadline(req)?;
        let source_start = req["start"].as_u64().unwrap_or(0);
        let mut coverage = None;
        if let (Some(profile), Some(key)) = (&e.manifest.analysis, req.get("key")) {
            let key: ObjectRef = serde_json::from_value(key.clone())?;
            let (_, _, identity) = self.bound(&key, cancel)?;
            let at = |v: u64| -> Result<Time> {
                Ok(Time::new(
                    i64::try_from(v).map_err(|_| Error::invalid("analysis source span"))?,
                    i64::from(rate),
                )?)
            };
            let source_end = source_start
                .checked_add(count as u64)
                .ok_or_else(|| Error::invalid("analysis source span"))?;
            coverage = Some(Coverage {
                media: exchange::media_json(&identity),
                range: exchange::range_json(Span::new(at(source_start)?, at(source_end)?)?),
                context: profile.context.clone(),
                precision: profile.precision.clone(),
                model: profile.model.clone(),
                input_sha256: input_sha256.clone(),
            });
        }
        let start = std::time::Instant::now();
        e.attempts.set(
            e.attempts
                .get()
                .checked_add(1)
                .ok_or_else(|| Error::invalid("analysis counter exhausted"))?,
        );
        let raw = e.call_controlled(
            "run",
            json!({"rate":rate,"samples":samples,"parameters":parameters}),
            timeout,
            cancel,
        )?;
        let result: IntelligenceResult = serde_json::from_slice(&raw)?;
        result.validate(count)?;
        if e.manifest
            .analysis
            .as_ref()
            .is_some_and(|m| m.model != result.model)
        {
            return Err(Error::invalid(
                "analysis model differs from registered resource version",
            ));
        }
        cancel.check()?;
        let mut reply = json!({"result":result,"receipt":{
            "capability":e.manifest.id,"version":e.manifest.version,"implementation":e.manifest.implementation,
            "executable_sha256":e.digest(),"input_sha256":input_sha256,
            "output_sha256":format!("{:x}",Sha256::digest(raw)),"rate":rate,"samples":count,
            "local_object":req.get("key"),"source_start":source_start,
            "parameters":parameters,"precision":e.manifest.analysis.as_ref().map_or("Segment", |m|m.precision.as_str()),
            "elapsed_ms":start.elapsed().as_millis(),
        }});
        if e.manifest.analysis.is_some() {
            reply["coverage"] = json!(coverage);
            reply["receipt"]["attempt"] = json!(e.attempts.get());
        }
        Ok(reply)
    }

    fn assess_analysis(&self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let owner = tom_core::Endpoint::Prompt(val(req, "prompt")?);
        let property: PropertyRef = val(req, "property")?;
        let object = val(req, "object")?;
        let (_, _, identity) = self.bound(&object, cancel)?;
        let Format::Audio(audio) = &identity.format else {
            return Err(Error::invalid("analysis media must be Audio"));
        };
        let span = exchange::range(&req["range"])?;
        let duration = Time::new(
            i64::try_from(audio.samples).map_err(|_| Error::invalid("analysis extent"))?,
            i64::from(audio.rate),
        )?;
        if span.end() > duration {
            return Err(Error::invalid("analysis request outside media"));
        }
        let query = self.project.query();
        let property = query
            .owned_properties()
            .find(|p| {
                p.property.key == property
                    && p.property.representation == COVERAGE
                    && p.owner == owner
            })
            .ok_or_else(|| {
                Error::invalid("coverage is not attached to the requested prompt version")
            })?;
        let coverage: Coverage =
            serde_json::from_value(exchange::parse_value(&property.property.value)?)?;
        let mut result = coverage.assess(
            &exchange::media_json(&identity),
            span,
            field(req, "context")?,
            field(req, "precision")?,
        )?;
        result["revision"] = json!(query.revision());
        Ok(result)
    }

    fn compute(&self, req: &Value, cancel: &Cancel, verify: bool) -> Result<Value> {
        let builtin = field(req, "id")? == "tom.gain" && field(req, "version")? == "1";
        let (rate, output, contract) = if builtin {
            let gain: i64 = val(req, "gain_milli")?;
            if !(-8000..=8000).contains(&gain) {
                return Err(Error::invalid("gain limit"));
            }
            let (rate, mut samples) = self.audio_input(req, 65536, cancel)?;
            for sample in &mut samples {
                *sample = (i64::from(*sample) * gain / 1000).clamp(-32768, 32767) as i16;
            }
            (rate, samples, ComputationContract::gain())
        } else {
            let e = self.capability(req, "computation")?;
            let (rate, samples) = self.audio_input(req, e.manifest.max_samples, cancel)?;
            let len = samples.len();
            let out = e.call_controlled(
                "run",
                json!({"rate":rate,"samples":samples}),
                deadline(req)?,
                cancel,
            )?;
            let data: Value = serde_json::from_slice(&out)?;
            let output: Vec<i16> = val(&data, "samples")?;
            if val::<u32>(&data, "rate")? != rate || output.len() != len {
                return Err(Error::invalid("computation returned incompatible PCM"));
            }
            (
                rate,
                output,
                e.manifest
                    .computation
                    .clone()
                    .ok_or_else(|| Error::invalid("contract"))?,
            )
        };
        cancel.check()?;
        if verify {
            let reference: Vec<i16> = val(req, "reference")?;
            contract.verify(&output, &reference)?;
            return Ok(json!({"rate":rate,"samples":output,"contract":contract,"verified":true}));
        }
        Ok(json!({"rate":rate,"samples":output}))
    }

    fn import(&mut self, req: &Value, commit: bool, c: &Cancel, access: Access) -> Result<Value> {
        let text = field(req, "document")?;
        let version = req
            .get("version")
            .map(|_| field(req, "version"))
            .transpose()?
            .unwrap_or("1");
        if !matches!(version, "1" | "2") {
            return Err(Error::invalid("unsupported exchange version"));
        }
        let graph_profile = version == "2";
        let doc = if graph_profile {
            graph::read(text)?
        } else {
            exchange::read(text)?
        };
        let expected = revision(req)?;
        let q = self.project.query();
        if q.revision() != expected {
            return Err(Error::Conflict);
        }
        let bound = if req.get("object").is_some() {
            access.require(Access::Read)?;
            let key: ObjectRef = self.key(req)?;
            let (_, _, identity) = self.bound(&key, c)?;
            Some((key, exchange::media_json(&identity)))
        } else {
            None
        };
        let legacy = if graph_profile {
            doc.get("legacy")
        } else {
            Some(&doc)
        };
        let mut edits = if let Some(legacy) = legacy {
            self.legacy_edits(legacy, bound.as_ref())?
        } else {
            Vec::new()
        };
        if graph_profile {
            let map: Vec<(Value, ObjectRef)> = req
                .get("media_bindings")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()?
                .unwrap_or_default();
            if map.len() > 64 {
                return Err(Error::invalid("media binding budget"));
            }
            let mut verified = BTreeMap::new();
            for (reference, key) in map {
                access.require(Access::Read)?;
                let (_, _, identity) = self.bound(&key, c)?;
                if reference != graph::media_ref(&exchange::media_json(&identity))? {
                    return Err(tom_media::Error::Replaced.into());
                }
                if verified.insert(exchange::key(&reference)?, key).is_some() {
                    return Err(Error::Conflict);
                }
            }
            edits.extend(graph::plan(&doc, &q, |reference, media| {
                if let Some(key) = verified.get(&exchange::key(reference)?) {
                    return Ok(key.clone());
                }
                match &bound {
                    Some((key, identity)) if identity == media => Ok(key.clone()),
                    Some(_) => Err(tom_media::Error::Replaced.into()),
                    None => Err(Error::invalid("media identity unverified")),
                }
            })?);
            if !commit && !edits.is_empty() {
                let mut preview = Model::restore(self.project.checkpoint())?;
                preview.commit(preview.revision(), edits.iter().cloned())?;
            }
        }
        let changes = edits.len();
        let revision = if commit && changes != 0 {
            self.project.commit(expected, edits)?
        } else {
            expected
        };
        Ok(json!({"revision":revision,"changes":changes,"committed":commit}))
    }

    fn legacy_edits(&self, val: &Value, bound: Option<&(ObjectRef, Value)>) -> Result<Vec<Edit>> {
        let q = self.project.query();
        let present: BTreeMap<_, _> = q.open_properties().map(|p| (&p.key, p)).collect();
        let mut edits = Vec::new();
        if let Some(ext) = val.get("extensions") {
            let p = OpenProperty {
                key: PropertyRef::new(exchange::EXTENSION_KEY, 1)?,
                representation: exchange::EXTENSIONS.into(),
                value: serde_json::to_string(ext)?,
            };
            add(&present, p, &mut edits)?;
        }
        for record in val["records"].as_array().unwrap() {
            let p = exchange::property(record)?;
            let k = p.key.clone();
            add(&present, p, &mut edits)?;
            if let Some(media) = record.get("media") {
                let (key, identity) =
                    bound.ok_or_else(|| Error::invalid("media identity unverified"))?;
                if media != identity {
                    return Err(tom_media::Error::Replaced.into());
                }
                let scope = if let Some(range) = record.get("range") {
                    DescriptionScope::Exact(exchange::range(range)?)
                } else {
                    DescriptionScope::SourceOnly
                };
                let relation = Description {
                    object: key.clone(),
                    property: k.clone(),
                    scope,
                };
                let id = relation_id(&k);
                match q.description(&id) {
                    Some(old) if old != &relation => return Err(Error::Conflict),
                    Some(_) => {}
                    None => edits.push(Edit::AddDescription {
                        id,
                        description: relation,
                    }),
                }
            }
        }
        Ok(edits)
    }

    fn key(&self, req: &Value) -> Result<ObjectRef> {
        val(req, "object")
    }
    fn export(&self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let q = self.project.query();
        let graph_active = q.prompts().next().is_some()
            || q.owned_properties().next().is_some()
            || q.semantic_relations().next().is_some()
            || q.open_properties().any(graph::is_graph_property);
        let profile = req.get("version").and_then(Value::as_str).unwrap_or("1");
        if profile == "2" {
            if req.get("select").is_some() {
                return Err(Error::invalid("JSON v2 selection is not supported"));
            }
            let (legacy, _) = self.export_legacy(req)?;
            let payload = graph::write(&q, legacy, |key| {
                let (_, _, id) = self.bound(key, cancel)?;
                Ok(exchange::media_json(&id))
            })?;
            return Ok(json!({"document":payload,"revision":q.revision(),"omitted":0}));
        }
        if profile != "1" {
            return Err(Error::invalid("unsupported exchange version"));
        }
        if graph_active && req.get("select").is_none() {
            return Err(Error::invalid(
                "complete graph cannot be preserved in JSON v1; use version 2",
            ));
        }
        let (legacy, omitted) = self.export_legacy(req)?;
        Ok(
            json!({"document":serde_json::to_string_pretty(&legacy)?,"revision":q.revision(),"omitted":omitted}),
        )
    }

    fn export_legacy(&self, req: &Value) -> Result<(Value, usize)> {
        let q = self.project.query();
        let selection = if let Some(a) = req.get("select") {
            Some(
                a.as_array()
                    .ok_or_else(|| Error::invalid("selection"))?
                    .iter()
                    .map(exchange::key)
                    .collect::<Result<std::collections::BTreeSet<_>>>()?,
            )
        } else {
            None
        };
        let mut records = Vec::new();
        let mut extensions = None;
        let mut omitted = 0;
        for p in q.open_properties().filter(|p| !graph::is_graph_property(p)) {
            if p.representation == exchange::REPRESENTATION {
                if selection.as_ref().is_none_or(|s| s.contains(&p.key)) {
                    records.push(exchange::parse_value(&p.value)?);
                } else {
                    omitted += 1;
                }
            } else if p.representation == exchange::EXTENSIONS
                && p.key.id() == exchange::EXTENSION_KEY
            {
                extensions = Some(exchange::parse_value(&p.value)?);
            } else if selection.as_ref().is_none_or(|s| s.contains(&p.key)) {
                return Err(Error::invalid(
                    "stored open representation cannot be preserved in JSON v1",
                ));
            } else {
                omitted += 1;
            }
        }
        if selection.is_some_and(|s| s.len() != records.len()) {
            return Err(Error::invalid("unknown selection"));
        }
        let document = exchange::document(records, extensions);
        exchange::validate_document(&document, "1")?;
        let text = serde_json::to_string(&document)?;
        exchange::read(&text)?;
        Ok((document, omitted))
    }

    fn visual_frames(&self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let worker = self.capability(&req["adapter"], "visual")?;
        let instance: Instance = val(req, "instance")?;
        let component = Component::open(&self.resources, &instance.component)?;
        let times: Vec<Time> = val(req, "times")?;
        let output = req
            .get("file")
            .map(|_| output_path(&self.outputs, field(req, "file")?))
            .transpose()?;
        let batch = component.frames(
            worker,
            &instance,
            &times,
            MAX_BATCH_BYTES,
            deadline(req)?,
            cancel,
        )?;
        if let Some(path) = output {
            write_new(&path, &batch.frames.concat())?;
        }
        Ok(json!({"receipt":batch.receipt,"revision":self.project.query().revision()}))
    }

    fn visual_overlays(
        &self,
        req: &Value,
        composition: &Composition<'_>,
        cancel: &Cancel,
    ) -> Result<Vec<OverlayBatch>> {
        let Some(layers) = req.get("overlays") else {
            return Ok(Vec::new());
        };
        let layers: Vec<Layer> = serde_json::from_value(layers.clone())?;
        if layers.is_empty() {
            return Ok(Vec::new());
        }
        if layers.len() > 8
            || composition.frames_per_second == 0
            || composition.frames_per_second > 120
            || composition.end <= Time::ZERO
            || composition.end.ceil_sample(composition.frames_per_second)? > MAX_OUTPUT_FRAMES
        {
            return Err(Error::invalid("visual composition budget"));
        }
        let worker = self.capability(&req["visual_adapter"], "visual")?;
        let mut output = Vec::new();
        let mut remaining = MAX_BATCH_BYTES;
        for layer in layers {
            let component = Component::open(&self.resources, &layer.instance.component)?;
            component.validate_placement(
                layer.x,
                layer.y,
                composition.width,
                composition.height,
            )?;
            let (indices, times): (Vec<_>, Vec<_>) = component
                .frame_times(&layer, composition.frames_per_second, composition.end)?
                .into_iter()
                .unzip();
            if times.is_empty() {
                continue;
            }
            let batch = component.frames(
                worker,
                &layer.instance,
                &times,
                remaining,
                deadline(req)?,
                cancel,
            )?;
            remaining -= batch.frames.len() * component.frame_bytes();
            output.push(OverlayBatch {
                x: layer.x,
                y: layer.y,
                width: batch.width,
                height: batch.height,
                frames: indices.into_iter().zip(batch.frames).collect(),
                receipt: batch.receipt,
            });
        }
        Ok(output)
    }

    fn render(&self, req: &Value, cancel: &Cancel) -> Result<Value> {
        let audio_spec: Vec<(String, i32)> = val(req, "audio")?;
        let visual_spec: Vec<(String, u32, u32)> = val(req, "visual")?;
        if audio_spec.len() > 8 || visual_spec.len() > 8 {
            return Err(Error::invalid("layer count"));
        }
        let query = self.project.query();
        let mut owned = BTreeMap::new();
        for id in audio_spec
            .iter()
            .map(|(id, _)| id)
            .chain(visual_spec.iter().map(|(id, _, _)| id))
        {
            let usage = query
                .usage(id)
                .ok_or_else(|| Error::invalid("media use missing"))?;
            if !owned.contains_key(&usage.object) {
                owned.insert(usage.object.clone(), self.bound(&usage.object, cancel)?);
            }
        }
        let audio = audio_spec
            .iter()
            .map(|(id, gain)| {
                let u = query.usage(id).unwrap();
                let (p, m, _) = &owned[&u.object];
                AudioUse {
                    provider: p,
                    member: *m,
                    source: u.source,
                    target: u.target,
                    gain_milli: *gain,
                }
            })
            .collect();
        let visual = visual_spec
            .iter()
            .map(|(id, x, y)| {
                let u = query.usage(id).unwrap();
                let (p, m, _) = &owned[&u.object];
                VisualUse {
                    provider: p,
                    member: *m,
                    source: u.source,
                    target: u.target,
                    x: *x,
                    y: *y,
                }
            })
            .collect();
        let plan = Composition {
            audio,
            visual,
            end: val(req, "end")?,
            rate: val(req, "rate")?,
            frames_per_second: val(req, "fps")?,
            width: val(req, "width")?,
            height: val(req, "height")?,
        };
        let path = output_path(&self.outputs, field(req, "file")?)?;
        let batches = self.visual_overlays(req, &plan, cancel)?;
        let overlays: Vec<_> = batches
            .iter()
            .map(|b| RgbaOverlay {
                width: b.width,
                height: b.height,
                x: b.x,
                y: b.y,
                frames: &b.frames,
            })
            .collect();
        let receipt =
            tom_media::render_with_overlays(&self.ffmpeg, &plan, &overlays, &path, cancel)?;
        let mut result = json!({"receipt":receipt,"revision":query.revision()});
        if !batches.is_empty() {
            result["visual_receipts"] =
                json!(batches.into_iter().map(|b| b.receipt).collect::<Vec<_>>());
        }
        Ok(result)
    }
}

fn deadline(req: &Value) -> Result<Duration> {
    let millis = req
        .get("timeout_ms")
        .map(|_| val::<u64>(req, "timeout_ms"))
        .transpose()?
        .unwrap_or(5000);
    if !(1..=30000).contains(&millis) {
        return Err(Error::invalid("timeout outside 1–30000 ms"));
    }
    Ok(Duration::from_millis(millis))
}

fn relation_id(k: &PropertyRef) -> String {
    format!("{}/{}", k.id(), k.version())
}
fn add(
    present: &BTreeMap<&PropertyRef, &OpenProperty>,
    p: OpenProperty,
    edits: &mut Vec<Edit>,
) -> Result<()> {
    if let Some(old) = present.get(&p.key) {
        if *old != &p {
            return Err(Error::Conflict);
        }
    } else {
        edits.push(Edit::RegisterOpenProperty(p));
    }
    Ok(())
}
fn zeros(start: u64, end: u64, limit: usize) -> Result<Vec<i16>> {
    let count = end
        .checked_sub(start)
        .filter(|v| *v <= limit as u64)
        .ok_or_else(|| Error::invalid("sample budget"))?;
    Ok(vec![0; count as usize])
}
fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    let mut temp = [0; 16];
    getrandom::fill(&mut temp).map_err(|_| Error::invalid("temporary name"))?;
    let tmp = path.with_file_name(format!(".tom-exchange-{:032x}", u128::from_be_bytes(temp)));
    let mut handle = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result = (|| {
        handle.write_all(data)?;
        handle.sync_all()?;
        fs::hard_link(&tmp, path)
    })();
    let _ = fs::remove_file(tmp);
    Ok(result?)
}
