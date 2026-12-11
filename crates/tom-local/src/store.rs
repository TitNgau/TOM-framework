use crate::{Error, OriginalBinding, Result, hex_digest, pcm::verify_pcm};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions, TryLockError},
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tom_core::{
    Checkpoint, Edit, IssuerId, MAX_TEXT_BYTES, Model, ObjectId, ObjectRef, ObjectVersion, Query,
    RestoreTimings, Revision,
};

const FORMAT: &str = "tom.project";
const MAJOR: u32 = 1;
const MINOR: u32 = 3;
const ORIGINAL_MINOR: u32 = 4;
const MAX_SNAPSHOT: u64 = 256 * 1024 * 1024;
const MAX_TEXT_RESOURCES: usize = 256 * 1024 * 1024;
const SNAPSHOT: &str = "state.json";

/// Physical limits for local checkpoint I/O. Existing callers retain the defaults.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectPolicy {
    pub snapshot_bytes: u64,
    pub text_resource_bytes: usize,
}
impl Default for ProjectPolicy {
    fn default() -> Self {
        Self {
            snapshot_bytes: MAX_SNAPSHOT,
            text_resource_bytes: MAX_TEXT_RESOURCES,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    format: &'a str,
    major: u32,
    minor: u32,
    sha256: &'a str,
    #[serde(borrow)]
    payload: &'a RawValue,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    writer_root: PathBuf,
    writer_directory: [u64; 2],
    model: Checkpoint,
    bindings: Vec<(ObjectRef, PathBuf)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    media: Vec<(ObjectRef, MediaBinding)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    originals: Vec<(ObjectRef, OriginalBinding)>,
}

/// Host-owned binding facts for a verified media member.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaBinding {
    pub path: PathBuf,
    pub container_sha256: String,
    pub stream: u32,
    pub channel: Option<u32>,
}

impl MediaBinding {
    fn evidence_key(&self) -> String {
        format!(
            "sha256:{}:{}:{:?}",
            self.container_sha256, self.stream, self.channel
        )
    }

    fn valid(&self) -> bool {
        self.path.is_absolute()
            && self.path.to_str().is_some()
            && self.container_sha256.len() == 64
            && self
                .container_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

/// A single writer of a local authority directory. Dropping it releases ownership.
/// Model edits and explicit saves are separate, and never write the PCM resource.
pub struct Project {
    pub(super) root: PathBuf,
    _lock: File,
    policy: ProjectPolicy,
    pub(super) model: Model,
    bindings: BTreeMap<ObjectRef, PathBuf>,
    media: BTreeMap<ObjectRef, MediaBinding>,
    pub(super) originals: BTreeMap<ObjectRef, OriginalBinding>,
    saved: Option<Revision>,
}

/// Timing breakdown for a fully validated open, including both historical branches.
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenTimings {
    pub read: Duration,
    pub envelope_parse: Duration,
    pub checksum: Duration,
    pub payload_parse: Duration,
    pub bindings_validation: Duration,
    pub model: RestoreTimings,
}

impl Project {
    /// Create a new authority directory. Existing state is never overwritten.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        Self::create_with_policy(path, ProjectPolicy::default())
    }

    pub fn create_with_policy(path: impl AsRef<Path>, policy: ProjectPolicy) -> Result<Self> {
        fs::create_dir(path.as_ref())?;
        let root = path.as_ref().canonicalize()?;
        let mut project = Self::empty(root, true, policy)?;
        fs::create_dir(project.root.join("text"))?;
        project.saved = None;
        Ok(project)
    }

    fn empty(root: PathBuf, initialize: bool, policy: ProjectPolicy) -> Result<Self> {
        Ok(Self {
            _lock: lock(&root, initialize)?,
            policy,
            root,
            model: Model::new()?,
            bindings: BTreeMap::new(),
            media: BTreeMap::new(),
            originals: BTreeMap::new(),
            saved: None,
        })
    }

    pub fn issuer(&self) -> IssuerId {
        self.model.issuer()
    }

    pub fn new_object_ref(&self) -> Result<ObjectRef> {
        Ok(self.model.new_object_ref()?)
    }

    pub fn next_object_ref(&self, id: ObjectId) -> Result<ObjectRef> {
        Ok(self.model.next_object_ref(id)?)
    }

    /// Create an independent writer for a deliberate fork. Existing versions
    /// retain their original issuer and are read-only in the new authority.
    pub fn fork(&self, destination: impl AsRef<Path>) -> Result<Self> {
        let mut project = Self::create_with_policy(destination, self.policy)?;
        project.model = self.model.fork()?;
        project.bindings = self.bindings.clone();
        project.media = self.media.clone();
        project.originals = self.originals.clone();
        self.fork_original_indexes(&project)?;
        self.fork_media(&project)?;
        project.save()?;
        Ok(project)
    }

    /// Open only an existing valid checkpoint and start a new writer session.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::open_profiled(path)?.0)
    }

    pub fn open_with_policy(path: impl AsRef<Path>, policy: ProjectPolicy) -> Result<Self> {
        Ok(Self::open_profiled_with_policy(path, policy)?.0)
    }

    pub fn open_profiled(path: impl AsRef<Path>) -> Result<(Self, OpenTimings)> {
        Self::open_profiled_with_policy(path, ProjectPolicy::default())
    }

    pub fn open_profiled_with_policy(
        path: impl AsRef<Path>,
        policy: ProjectPolicy,
    ) -> Result<(Self, OpenTimings)> {
        let root = path.as_ref().canonicalize()?;
        if !root.join("state.lock").exists() {
            #[derive(Deserialize)]
            struct FormatProbe {
                format: Option<String>,
            }
            let bytes = read_bounded(&root.join(SNAPSHOT), policy.snapshot_bytes)?;
            let probe: FormatProbe =
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
            return if probe.format.as_deref() == Some(FORMAT) {
                Err(Error::InvalidSnapshot)
            } else {
                Err(Error::UnsupportedFormat)
            };
        }
        let mut project = Self::empty(root, false, policy)?;
        let timings = project.load_snapshot(&project.root.join(SNAPSHOT))?;
        project.recover_media_staging()?;
        Ok((project, timings))
    }

    fn load_snapshot(&mut self, input: &Path) -> Result<OpenTimings> {
        let start = Instant::now();
        let bytes = read_bounded(input, self.policy.snapshot_bytes)?;
        let read = start.elapsed();
        let start = Instant::now();
        let envelope: Envelope = match serde_json::from_slice(&bytes) {
            Ok(envelope) => envelope,
            Err(_) => {
                #[derive(Deserialize)]
                struct FormatProbe {
                    schema: Option<u32>,
                }
                if let Ok(probe) = serde_json::from_slice::<FormatProbe>(&bytes)
                    && probe.schema.is_some()
                {
                    return Err(Error::UnsupportedFormat);
                }
                return Err(Error::InvalidSnapshot);
            }
        };
        let envelope_parse = start.elapsed();
        if envelope.format != FORMAT {
            return Err(Error::UnsupportedFormat);
        }
        if envelope.major != MAJOR {
            return Err(Error::UnsupportedSchema(envelope.major));
        }
        if !(1..=ORIGINAL_MINOR).contains(&envelope.minor) {
            return Err(Error::UnsupportedMinor(envelope.minor));
        }
        let start = Instant::now();
        let raw = envelope.payload.get();
        if checksum(raw) != envelope.sha256 {
            return Err(Error::InvalidSnapshot);
        }
        let checksum = start.elapsed();
        let start = Instant::now();
        let mut payload: Saved = serde_json::from_str(raw).map_err(|_| Error::InvalidSnapshot)?;
        if payload.writer_root != self.root
            || payload.writer_directory != directory_identity(&self.root)?
        {
            return Err(Error::WriterMoved);
        }
        let mut total = 0;
        payload.model.hydrate_texts(|digest| {
            let text = self.read_text(digest, self.policy.text_resource_bytes - total)?;
            total += text.len();
            Ok::<_, Error>(text)
        })?;
        let payload_parse = start.elapsed();
        let envelope_minor = envelope.minor;
        if envelope_minor < ORIGINAL_MINOR && payload.model.uses_production_media() {
            return Err(Error::InvalidSnapshot);
        }
        drop(bytes);
        let start = Instant::now();
        let mut bindings = BTreeMap::new();
        for (key, path) in payload.bindings {
            if !payload.model.knows_audio(&key)
                || !path.is_absolute()
                || bindings.insert(key, path).is_some()
            {
                return Err(Error::InvalidSnapshot);
            }
        }
        let mut media = BTreeMap::new();
        for (key, binding) in payload.media {
            if !payload.model.knows_object(&key)
                || !binding.valid()
                || payload.model.media_resource(&key) != Some(binding.evidence_key().as_str())
                || media.insert(key, binding).is_some()
            {
                return Err(Error::InvalidSnapshot);
            }
        }
        let mut originals = BTreeMap::new();
        for (key, binding) in payload.originals {
            if envelope_minor < ORIGINAL_MINOR
                || !binding.path.is_absolute()
                || payload
                    .model
                    .original_media(&key)
                    .is_none_or(|media| media.source_bytes != binding.stamp.bytes)
                || originals.insert(key, binding).is_some()
            {
                return Err(Error::InvalidSnapshot);
            }
        }
        let saved = payload.model.revision();
        let bindings_validation = start.elapsed();
        let (model, timing) =
            Model::restore_profiled(payload.model).map_err(|error| match error {
                tom_core::Error::InvalidCheckpoint => Error::InvalidSnapshot,
                other => Error::Core(other),
            })?;
        self.model = model;
        self.bindings = bindings;
        self.media = media;
        self.originals = originals;
        self.saved = Some(saved);
        Ok(OpenTimings {
            read,
            envelope_parse,
            checksum,
            payload_parse,
            bindings_validation,
            model: timing,
        })
    }

    pub fn query(&self) -> Query<'_> {
        self.model.query()
    }

    pub fn checkpoint(&self) -> Checkpoint {
        self.model.checkpoint()
    }

    pub fn history_depth(&self) -> (usize, usize) {
        self.model.history_depth()
    }

    /// Returns the identity actually recorded in the last published checkpoint.
    pub fn saved_revision(&self) -> Option<Revision> {
        self.saved
    }

    pub fn commit(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<Revision> {
        Ok(self.model.commit(expected, edits)?)
    }

    pub fn commit_checked(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
        check: impl FnMut() -> tom_core::Result<()>,
    ) -> Result<Revision> {
        Ok(self.model.commit_checked(expected, edits, check)?)
    }

    pub fn verify_edits(
        &mut self,
        expected: Revision,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<()> {
        Ok(self.model.verify_edits(expected, edits)?)
    }

    pub fn undo(&mut self, expected: Revision) -> Result<Revision> {
        Ok(self.model.undo(expected)?)
    }

    pub fn redo(&mut self, expected: Revision) -> Result<Revision> {
        Ok(self.model.redo(expected)?)
    }

    pub fn commit_scoped(
        &mut self,
        expected: Revision,
        label: tom_core::ActionLabel,
        edits: Vec<Edit>,
    ) -> Result<Revision> {
        Ok(self.model.commit_scoped(expected, label, edits)?)
    }

    pub fn undo_in_scope(
        &mut self,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, tom_core::ActionLabel)> {
        Ok(self.model.undo_in_scope(expected, scope)?)
    }

    pub fn redo_in_scope(
        &mut self,
        expected: Revision,
        scope: &str,
    ) -> Result<(Revision, tom_core::ActionLabel)> {
        Ok(self.model.redo_in_scope(expected, scope)?)
    }

    /// Set or replace the physical binding only if the original bytes match.
    pub fn bind_pcm(&mut self, key: &ObjectRef, path: impl AsRef<Path>) -> Result<()> {
        let input = path.as_ref();
        if input.to_str().is_none() {
            return Err(Error::InvalidBindingPath);
        }
        let path = input.canonicalize()?;
        if path.to_str().is_none() {
            return Err(Error::InvalidBindingPath);
        }
        let audio = self
            .query()
            .audio(key)
            .ok_or(tom_core::Error::MissingReference)?;
        verify_pcm(audio, &path)?;
        self.bindings.insert(*key, path);
        Ok(())
    }

    /// Re-open the bound file and check its actual bytes and length.
    pub fn verify_pcm(&self, key: &ObjectRef) -> Result<[u8; 32]> {
        let audio = self
            .query()
            .audio(key)
            .ok_or(tom_core::Error::MissingReference)?;
        let path = self.bindings.get(key).ok_or(Error::UnboundResource)?;
        verify_pcm(audio, path)
    }

    pub fn media_binding(&self, key: &ObjectRef) -> Option<&MediaBinding> {
        self.media.get(key)
    }

    /// Record a binding already checked by the media adapter.
    pub fn bind_verified(&mut self, key: ObjectRef, binding: MediaBinding) -> Result<()> {
        let query = self.model.query();
        let resource = match query.object(&key) {
            Some(ObjectVersion::Audio(audio)) => &audio.resource,
            Some(ObjectVersion::Visual(visual)) => &visual.resource,
            _ => return Err(Error::Core(tom_core::Error::MissingReference)),
        };
        if !binding.valid() {
            return Err(Error::InvalidBindingPath);
        }
        if *resource != binding.evidence_key() {
            return Err(Error::ResourceMismatch);
        }
        self.media.insert(key, binding);
        Ok(())
    }

    /// Commit a verified member and install its binding only after the edits succeed.
    pub fn register_media(
        &mut self,
        expected: Revision,
        object: ObjectVersion,
        binding: MediaBinding,
    ) -> Result<Revision> {
        if !binding.valid() {
            return Err(Error::InvalidBindingPath);
        }
        let resource = match &object {
            ObjectVersion::Audio(audio) => &audio.resource,
            ObjectVersion::Visual(visual) => &visual.resource,
            _ => {
                return Err(Error::Core(tom_core::Error::InvalidFormat));
            }
        };
        if *resource != binding.evidence_key() {
            return Err(Error::ResourceMismatch);
        }
        let key = *object.key();
        let revision = self.commit(expected, [Edit::RegisterObject(object)])?;
        if self.query().object(&key).is_some() {
            self.media.insert(key, binding);
        }
        Ok(revision)
    }

    /// The host must verify all media before admitting externally issued versions.
    pub fn import_verified(
        &mut self,
        expected: Revision,
        edits: Vec<Edit>,
        bindings: Vec<(ObjectRef, MediaBinding)>,
        check: impl FnMut() -> tom_core::Result<()>,
    ) -> Result<Revision> {
        self.import_verified_canonical(expected, edits, bindings, &[], check)
    }

    /// Atomically admit verified legacy bindings, staged native content and their logical references.
    pub fn import_verified_canonical(
        &mut self,
        expected: Revision,
        edits: Vec<Edit>,
        bindings: Vec<(ObjectRef, MediaBinding)>,
        native: &[(&tom_core::media::MediaObject, &Path)],
        check: impl FnMut() -> tom_core::Result<()>,
    ) -> Result<Revision> {
        if self.query().revision() != expected {
            return Err(tom_core::Error::Conflict.into());
        }
        let mut bytes = 0;
        let mut resources = BTreeSet::new();
        let incoming_texts = edits.iter().filter_map(|edit| match edit {
            Edit::AdmitObject(ObjectVersion::Text(text))
            | Edit::RegisterObject(ObjectVersion::Text(text)) => Some(text),
            _ => None,
        });
        for text in self.query().retained_texts().chain(incoming_texts) {
            if resources.insert(text.sha256()) {
                bytes += text.content()?.len();
                if bytes > self.policy.text_resource_bytes {
                    return Err(Error::ResourceLimit);
                }
            }
        }
        let mut proposed: BTreeMap<_, _> = edits
            .iter()
            .filter_map(|edit| match edit {
                Edit::AdmitObject(ObjectVersion::Audio(a))
                | Edit::RegisterObject(ObjectVersion::Audio(a)) => {
                    Some((a.key, a.resource.as_str()))
                }
                Edit::AdmitObject(ObjectVersion::Visual(v))
                | Edit::RegisterObject(ObjectVersion::Visual(v)) => {
                    Some((v.key, v.resource.as_str()))
                }
                _ => None,
            })
            .collect();
        for (key, binding) in &bindings {
            if !binding.valid() || proposed.remove(key) != Some(binding.evidence_key().as_str()) {
                return Err(Error::ResourceMismatch);
            }
        }
        if !proposed.is_empty() {
            return Err(Error::ResourceMismatch);
        }
        let mut native_edits = BTreeMap::new();
        for edit in &edits {
            if let Edit::AdmitObject(ObjectVersion::Media(media))
            | Edit::RegisterObject(ObjectVersion::Media(media)) = edit
                && native_edits.insert(media.key, media.as_ref()).is_some()
            {
                return Err(Error::ResourceMismatch);
            }
        }
        for (media, _) in native {
            if native_edits.remove(&media.key) != Some(*media) {
                return Err(Error::ResourceMismatch);
            }
        }
        if !native_edits.is_empty() {
            return Err(Error::ResourceMismatch);
        }
        let files = self.publish_canonical_batch(native)?;
        let revision = self.model.commit_ingress_checked(expected, edits, check)?;
        files.keep();
        for (key, binding) in bindings {
            if self.query().object(&key).is_some() {
                self.media.insert(key, binding);
            }
        }
        Ok(revision)
    }

    fn exchange_root(&self) -> Result<PathBuf> {
        let root = self.root.join("exchange");
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        if !root.symlink_metadata()?.file_type().is_dir() {
            return Err(Error::InvalidBindingPath);
        }
        Ok(root)
    }

    pub fn exchange_path(&self, digest: &str) -> Result<PathBuf> {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::InvalidBindingPath);
        }
        Ok(self.exchange_root()?.join(format!("{digest}.tom")))
    }
    fn text_root(&self) -> Result<PathBuf> {
        let directory = self.root.join("text");
        if !directory.symlink_metadata()?.file_type().is_dir() {
            return Err(Error::InvalidSnapshot);
        }
        Ok(directory)
    }

    fn read_text(&self, digest: [u8; 32], budget: usize) -> Result<String> {
        let path = self.text_root()?.join(hex_digest(&digest));
        let bytes = read_bounded(&path, MAX_TEXT_BYTES.min(budget) as u64)?;
        if Sha256::digest(&bytes)[..] != digest {
            return Err(Error::ResourceMismatch);
        }
        String::from_utf8(bytes).map_err(|_| Error::InvalidSnapshot)
    }

    fn publish_text(&self, digest: [u8; 32], text: &str) -> Result<()> {
        let directory = self.text_root()?;
        let name = hex_digest(&digest);
        let destination = directory.join(&name);
        match fs::symlink_metadata(&destination) {
            Ok(_) => return self.read_text(digest, MAX_TEXT_BYTES).map(|_| ()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let session = self.model.revision().to_string().replace(':', "-");
        let pending = directory.join(format!(".{name}-{session}.pending"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)?;
        let result = (|| {
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::hard_link(&pending, &destination)?;
            Ok::<_, Error>(())
        })();
        drop(file);
        let _ = fs::remove_file(pending);
        result
    }

    /// Publish immutable resources first, then replace the last checked checkpoint.
    pub fn save(&mut self) -> Result<Revision> {
        let revision = self.model.revision();
        let mut total = 0;
        let production = self.model.uses_production_media();
        let model = self.model.checkpoint_for_save(|digest, text| {
            if text.len() > self.policy.text_resource_bytes - total {
                return Err(Error::ResourceLimit);
            }
            total += text.len();
            self.publish_text(digest, text)
        })?;
        File::open(self.text_root()?)?.sync_all()?;
        #[derive(Serialize)]
        struct SavePayload<'a, M> {
            writer_root: &'a Path,
            writer_directory: [u64; 2],
            model: M,
            bindings: Vec<(&'a ObjectRef, &'a PathBuf)>,
            media: Vec<(&'a ObjectRef, &'a MediaBinding)>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            originals: Vec<(&'a ObjectRef, &'a OriginalBinding)>,
        }
        let payload = SavePayload {
            writer_root: &self.root,
            writer_directory: directory_identity(&self.root)?,
            model,
            bindings: self.bindings.iter().collect(),
            media: self.media.iter().collect(),
            originals: self.originals.iter().collect(),
        };
        let path = self.pending_path();
        let mut temp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let result = (|| {
            let minor = if production { ORIGINAL_MINOR } else { MINOR };
            write_snapshot(&mut temp, &payload, minor, self.policy.snapshot_bytes)?;
            temp.sync_all()?;
            drop(temp);
            fs::rename(&path, self.root.join(SNAPSHOT))?;
            Ok::<_, Error>(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(path);
            return Err(error);
        }
        self.saved = Some(revision);
        File::open(&self.root)
            .and_then(|directory| directory.sync_all())
            .map_err(Error::PublishUncertain)?;
        Ok(revision)
    }

    fn pending_path(&self) -> PathBuf {
        let id = self.model.revision().to_string().replace(':', "-");
        self.root.join(format!(".state-{id}.pending"))
    }
}

fn write_snapshot(
    file: &mut File,
    payload: &impl Serialize,
    minor: u32,
    budget: u64,
) -> Result<()> {
    struct HashOutput<W> {
        writer: W,
        hash: Sha256,
        remaining: u64,
    }
    impl<W: Write> Write for HashOutput<W> {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if data.len() as u64 > self.remaining {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            let count = self.writer.write(data)?;
            self.remaining -= count as u64;
            self.hash.update(&data[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.writer.flush()
        }
    }
    let header = format!(r#"{{"format":"{FORMAT}","major":{MAJOR},"minor":{minor},"sha256":""#);
    let suffix = b"\",\"payload\":";
    file.write_all(header.as_bytes())?;
    file.write_all(&[b'0'; 64])?;
    file.write_all(suffix)?;
    // The JSON encoder emits small fragments. Hash each buffered block rather
    // than invoking SHA-256 for every fragment of the same bounded payload.
    let mut output = BufWriter::with_capacity(
        64 * 1024,
        HashOutput {
            writer: &mut *file,
            hash: Sha256::new(),
            remaining: budget
                .checked_sub((header.len() + 64 + suffix.len() + 1) as u64)
                .ok_or(Error::ResourceLimit)?,
        },
    );
    serde_json::to_writer(&mut output, payload).map_err(|error| {
        if let Some(kind) = error.io_error_kind() {
            snapshot_write_error(std::io::Error::new(kind, error))
        } else {
            Error::InvalidSnapshot
        }
    })?;
    let output = output
        .into_inner()
        .map_err(|error| snapshot_write_error(error.into_error()))?;
    let digest = hex_digest(&output.hash.finalize().into());
    file.write_all(b"}")?;
    file.seek(SeekFrom::Start(header.len() as u64))?;
    file.write_all(digest.as_bytes())?;
    Ok(())
}

fn snapshot_write_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::FileTooLarge {
        Error::ResourceLimit
    } else {
        Error::Io(error)
    }
}

fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.file_type().is_file() {
        return Err(Error::InvalidSnapshot);
    }
    if metadata.len() > max {
        return Err(Error::ResourceLimit);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::ResourceLimit);
    }
    Ok(bytes)
}

fn checksum(raw: &str) -> String {
    hex_digest(&Sha256::digest(raw.as_bytes()).into())
}

fn directory_identity(path: &Path) -> Result<[u64; 2]> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = path.metadata()?;
        Ok([metadata.dev(), metadata.ino()])
    }
    #[cfg(not(unix))]
    {
        let created = path
            .metadata()?
            .created()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::InvalidSnapshot)?;
        Ok([created.as_secs(), u64::from(created.subsec_nanos())])
    }
}

fn lock(root: &Path, initialize: bool) -> Result<File> {
    let path = root.join("state.lock");
    if !initialize && !path.symlink_metadata()?.file_type().is_file() {
        return Err(Error::InvalidSnapshot);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(initialize)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Busy),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tom_core::{Precision, PropertyRef, PropertyVersion};

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static SUFFIX: AtomicU64 = AtomicU64::new(0);
            let nonce = SUFFIX.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tom-local-{}-{nonce}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn write_failure_preserves_last_published_state() {
        let temp = Temp::new();
        let root = temp.0.join("project");
        let mut project = Project::create(&root).unwrap();
        let initial = project.save().unwrap();
        let snapshot = fs::read(root.join(SNAPSHOT)).unwrap();
        let key = PropertyRef::new("new", 1).unwrap();
        let next = project
            .commit(
                initial,
                [Edit::RegisterProperty(PropertyVersion {
                    key: key.clone(),
                    text: "unsaved".into(),
                    provenance: "test author".into(),
                    precision: Precision::Unspecified,
                })],
            )
            .unwrap();
        fs::create_dir(project.pending_path()).unwrap();
        let error = project.save().unwrap_err();
        assert!(
            matches!(error, Error::Io(ref io) if io.kind() == std::io::ErrorKind::AlreadyExists)
        );
        eprintln!(
            "F1 controlled save failure: {error}; published SHA-256 {}",
            hex_digest(&Sha256::digest(&snapshot).into())
        );
        assert_eq!(project.saved_revision(), Some(initial));
        assert_eq!(project.query().revision(), next);
        assert!(project.query().property(&key).is_some());
        assert_eq!(fs::read(root.join(SNAPSHOT)).unwrap(), snapshot);
        drop(project);
        let mut restored = Project::open(root).unwrap();
        assert_eq!(restored.saved_revision(), Some(initial));
        assert!(restored.query().property(&key).is_none());
        assert!(matches!(
            restored.undo(next),
            Err(Error::Core(tom_core::Error::Conflict))
        ));
        restored.save().unwrap(); // An abandoned temporary path cannot become authority.
    }

    #[test]
    fn format_and_checksum_are_rejected_without_replacement() {
        let temp = Temp::new();
        let root = temp.0.join("project");
        let mut project = Project::create(&root).unwrap();
        project.save().unwrap();
        assert!(matches!(Project::open(&root), Err(Error::Busy)));
        drop(project);
        let file = root.join(SNAPSHOT);
        let original = fs::read_to_string(&file).unwrap();
        let unsupported = original.replacen("\"major\":1", "\"major\":99", 1);
        fs::write(&file, &unsupported).unwrap();
        assert!(matches!(
            Project::open(&root),
            Err(Error::UnsupportedSchema(99))
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), unsupported);
        let mut bad: Envelope = serde_json::from_str(&original).unwrap();
        let zeros = "0".repeat(64);
        bad.sha256 = &zeros;
        let wrong_hash = serde_json::to_vec(&bad).unwrap();
        fs::write(&file, &wrong_hash).unwrap();
        assert!(matches!(Project::open(&root), Err(Error::InvalidSnapshot)));
        assert_eq!(fs::read(&file).unwrap(), wrong_hash);
        fs::write(&file, original.as_bytes().split_at(15).0).unwrap();
        assert!(matches!(Project::open(&root), Err(Error::InvalidSnapshot)));
        assert!(Project::create(&root).is_err());
        assert_eq!(fs::read(&file).unwrap(), &original.as_bytes()[..15]);
    }

    #[test]
    fn text_resources_publish_before_checkpoint_and_interruption_preserves_authority() {
        let temp = Temp::new();
        let root = temp.0.join("project");
        let mut project = Project::create(&root).unwrap();
        let saved = project.save().unwrap();
        let old = fs::read(root.join(SNAPSHOT)).unwrap();
        let key = project.new_object_ref().unwrap();
        let text = tom_core::TextVersion::new(
            key,
            "资源独立\n",
            tom_core::TextOrigin::Human {
                author: "test".into(),
            },
        )
        .unwrap();
        let digest = text.sha256();
        project
            .commit(saved, [Edit::RegisterObject(ObjectVersion::Text(text))])
            .unwrap();
        let blob = root.join("text").join(hex_digest(&digest));

        fs::create_dir(&blob).unwrap();
        assert!(matches!(project.save(), Err(Error::InvalidSnapshot)));
        assert_eq!(fs::read(root.join(SNAPSHOT)).unwrap(), old);
        fs::remove_dir(&blob).unwrap();

        let interrupted = project.pending_path();
        fs::create_dir(&interrupted).unwrap();
        assert!(
            matches!(project.save(), Err(Error::Io(ref io)) if io.kind() == std::io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read(&blob).unwrap(), "资源独立\n".as_bytes());
        assert_eq!(fs::read(root.join(SNAPSHOT)).unwrap(), old);
        assert_eq!(project.saved_revision(), Some(saved));

        fs::remove_dir(interrupted).unwrap();
        project.save().unwrap();
        assert!(
            !fs::read_to_string(root.join(SNAPSHOT))
                .unwrap()
                .contains("资源独立")
        );
        drop(project);
        let project = Project::open(&root).unwrap();
        assert_eq!(
            project.query().text_version(&key).unwrap().content(),
            Ok("资源独立\n")
        );
        drop(project);
        fs::write(&blob, b"wrong").unwrap();
        assert!(matches!(Project::open(&root), Err(Error::ResourceMismatch)));
    }

    #[test]
    fn old_project_without_lock_is_not_mutated() {
        let temp = Temp::new();
        let root = temp.0.join("old");
        fs::create_dir(&root).unwrap();
        let old = br#"{"schema":4,"sha256":"old","payload":{}}"#;
        fs::write(root.join(SNAPSHOT), old).unwrap();
        assert!(matches!(
            Project::open(&root),
            Err(Error::UnsupportedFormat)
        ));
        assert_eq!(fs::read(root.join(SNAPSHOT)).unwrap(), old);
        assert_eq!(root.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn fork_preserves_both_branches_and_original_bytes() {
        let temp = Temp::new();
        let original = temp.0.join("original");
        let target = temp.0.join("compact");
        let key = |id| PropertyRef::new(id, 1).unwrap();
        let mut p = Project::create(&original).unwrap();
        for id in ["one", "two", "three"] {
            p.commit(
                p.query().revision(),
                [Edit::RegisterProperty(PropertyVersion {
                    key: key(id),
                    text: id.into(),
                    provenance: "fixture".into(),
                    precision: Precision::Segment,
                })],
            )
            .unwrap();
        }
        p.undo(p.query().revision()).unwrap();
        p.save().unwrap();
        drop(p);
        let old = fs::read(original.join(SNAPSHOT)).unwrap();
        let p = Project::open(&original).unwrap();
        let fork = p.fork(&target).unwrap();
        let copied = fork.saved_revision().unwrap();
        assert_ne!(p.issuer(), fork.issuer());
        drop(fork);
        assert_eq!(fs::read(original.join(SNAPSHOT)).unwrap(), old);
        assert!(p.fork(&target).is_err());
        let mut p = Project::open(&target).unwrap();
        assert_eq!(p.saved_revision(), Some(copied));
        assert_ne!(p.query().revision(), copied);
        assert_eq!(p.history_depth(), (2, 1));
        p.undo(p.query().revision()).unwrap();
        assert!(p.query().property(&key("one")).is_some());
        assert!(p.query().property(&key("two")).is_none());
        for id in ["two", "three"] {
            p.redo(p.query().revision()).unwrap();
            assert!(p.query().property(&key(id)).is_some());
        }
        p.save().unwrap();
        drop(p);
        let file = target.join(SNAPSHOT);
        let initial = fs::read(&file).unwrap();
        let envelope: Envelope = serde_json::from_slice(&initial).unwrap();
        assert_eq!((envelope.major, envelope.minor), (MAJOR, MINOR));
        let mut payload: serde_json::Value = serde_json::from_str(envelope.payload.get()).unwrap();
        payload["model"]["undo"][0]["properties"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!([["dangling", 1], true]));
        let raw = serde_json::to_string(&payload).unwrap();
        let digest = checksum(&raw);
        let payload = RawValue::from_string(raw).unwrap();
        let malformed = Envelope {
            format: FORMAT,
            major: MAJOR,
            minor: MINOR,
            sha256: &digest,
            payload: &payload,
        };
        let bytes = serde_json::to_vec(&malformed).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert!(matches!(
            Project::open(&target),
            Err(Error::InvalidSnapshot)
        ));
        assert_eq!(fs::read(file).unwrap(), bytes);
    }
}
