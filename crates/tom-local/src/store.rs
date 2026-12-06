use crate::{Error, Result, hex_digest, pcm::verify_pcm};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tom_core::{
    Checkpoint, CompactCheckpoint, Edit, Model, ObjectRef, Query, RestoreTimings, Revision,
};

const SCHEMA: u32 = 1;
const COMPACT_SCHEMA: u32 = 4;
const SNAPSHOT: &str = "state.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u32,
    sha256: String,
    payload: Box<RawValue>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<C> {
    model: C,
    bindings: Vec<(ObjectRef, PathBuf)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    media: Vec<(ObjectRef, MediaBinding)>,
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
    root: PathBuf,
    _lock: File,
    model: Model,
    bindings: BTreeMap<ObjectRef, PathBuf>,
    media: BTreeMap<ObjectRef, MediaBinding>,
    saved: Option<Revision>,
    compact_history: bool,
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
        Self::create_with_history(path.as_ref(), false)
    }

    /// Explicitly start a new authority that saves using compact checkpoint schema 4.
    pub fn create_compact(path: impl AsRef<Path>) -> Result<Self> {
        Self::create_with_history(path.as_ref(), true)
    }

    fn create_with_history(path: &Path, compact_history: bool) -> Result<Self> {
        let root = path;
        fs::create_dir(root)?;
        Ok(Self {
            root: root.canonicalize()?,
            _lock: lock(root)?,
            model: Model::new()?,
            bindings: BTreeMap::new(),
            media: BTreeMap::new(),
            saved: None,
            compact_history,
        })
    }

    /// Open only an existing valid checkpoint and start a new writer session.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::open_profiled(path)?.0)
    }

    pub fn open_profiled(path: impl AsRef<Path>) -> Result<(Self, OpenTimings)> {
        let root = path.as_ref().canonicalize()?;
        let guard = lock(&root)?;
        let mut project = Self {
            root,
            _lock: guard,
            model: Model::new()?,
            bindings: BTreeMap::new(),
            media: BTreeMap::new(),
            saved: None,
            compact_history: false,
        };
        let timings = project.load_snapshot(&project.root.join(SNAPSHOT))?;
        Ok((project, timings))
    }

    fn load_snapshot(&mut self, input: &Path) -> Result<OpenTimings> {
        let start = Instant::now();
        let bytes = fs::read(input)?;
        let read = start.elapsed();
        let start = Instant::now();
        let envelope: Envelope =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
        let envelope_parse = start.elapsed();
        drop(bytes);
        if !matches!(envelope.schema, SCHEMA | 2 | 3 | COMPACT_SCHEMA) {
            return Err(Error::UnsupportedSchema(envelope.schema));
        }
        let start = Instant::now();
        let raw = envelope.payload.get();
        if checksum(raw) != envelope.sha256 {
            return Err(Error::InvalidSnapshot);
        }
        let checksum = start.elapsed();
        let start = Instant::now();
        let payload: Saved<Checkpoint> = if envelope.schema == COMPACT_SCHEMA {
            let Saved {
                model,
                bindings,
                media,
            } = serde_json::from_str::<Saved<CompactCheckpoint>>(raw)
                .map_err(|_| Error::InvalidSnapshot)?;
            Saved {
                model: model.into(),
                bindings,
                media,
            }
        } else {
            serde_json::from_str(raw).map_err(|_| Error::InvalidSnapshot)?
        };
        let payload_parse = start.elapsed();
        let schema = envelope.schema;
        drop(envelope);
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
                || media.insert(key, binding).is_some()
            {
                return Err(Error::InvalidSnapshot);
            }
        }
        if schema == 1 && (!media.is_empty() || payload.model.requires_extended_schema()) {
            return Err(Error::InvalidSnapshot);
        }
        if schema < 3 && payload.model.requires_expression_schema() {
            return Err(Error::InvalidSnapshot);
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
        self.saved = Some(saved);
        self.compact_history = schema == COMPACT_SCHEMA;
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

    pub fn undo(&mut self, expected: Revision) -> Result<Revision> {
        Ok(self.model.undo(expected)?)
    }

    pub fn redo(&mut self, expected: Revision) -> Result<Revision> {
        Ok(self.model.redo(expected)?)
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
        self.bindings.insert(key.clone(), path);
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
        let q = self.model.query();
        if q.audio(&key).is_none() && q.visual(&key).is_none() {
            return Err(Error::Core(tom_core::Error::MissingReference));
        }
        if !binding.valid() {
            return Err(Error::InvalidBindingPath);
        }
        self.media.insert(key, binding);
        Ok(())
    }

    /// Publish a complete checkpoint. Until rename succeeds, the existing
    /// snapshot stays untouched. F1 makes no power-loss durability claim.
    pub fn save(&mut self) -> Result<Revision> {
        let model = self.model.checkpoint();
        let revision = model.revision();
        let schema = if self.compact_history {
            COMPACT_SCHEMA
        } else if model.requires_expression_schema() {
            3
        } else if model.requires_extended_schema() || !self.media.is_empty() {
            2
        } else {
            SCHEMA
        };
        let payload = Saved {
            model,
            media: self
                .media
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            bindings: self
                .bindings
                .iter()
                .map(|(key, path)| (key.clone(), path.clone()))
                .collect(),
        };
        let raw = if schema == COMPACT_SCHEMA {
            let Saved {
                model,
                bindings,
                media,
            } = payload;
            serde_json::to_string(&Saved {
                model: CompactCheckpoint::from(model),
                bindings,
                media,
            })
        } else {
            serde_json::to_string(&payload)
        }
        .map_err(|_| Error::InvalidSnapshot)?;
        let envelope = Envelope {
            schema,
            sha256: checksum(&raw),
            payload: RawValue::from_string(raw).map_err(|_| Error::InvalidSnapshot)?,
        };
        let data = serde_json::to_vec(&envelope).map_err(|_| Error::InvalidSnapshot)?;
        let path = self.pending_path();
        let mut temp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let result = (|| {
            temp.write_all(&data)?;
            temp.sync_all()?;
            drop(temp);
            fs::rename(&path, self.root.join(SNAPSHOT))
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(path);
            return Err(error.into());
        }
        self.saved = Some(revision);
        Ok(revision)
    }

    /// Copy a saved authority, validate it and apply explicitly selected edits.
    /// The source snapshot and any existing destination remain untouched.
    pub fn migrate_copy(
        source: &Path,
        destination: &Path,
        select: impl FnOnce(Query<'_>) -> Result<Vec<Edit>>,
    ) -> Result<Revision> {
        Self::copy_snapshot(source, destination, select, false)
    }

    /// Validate a saved authority and write its intact history to an explicitly selected new directory.
    pub fn compact_history_copy(source: &Path, destination: &Path) -> Result<Revision> {
        Self::copy_snapshot(source, destination, |_| Ok(Vec::new()), true)
    }

    fn copy_snapshot(
        source: &Path,
        destination: &Path,
        select: impl FnOnce(Query<'_>) -> Result<Vec<Edit>>,
        compact_history: bool,
    ) -> Result<Revision> {
        let source = File::open(source.join(SNAPSHOT))?;
        let mut target = Self::create(destination)?;
        let result = (|| {
            // Keep the original bytes in a private staging name until they can be validated.
            let path = target.root.join(".migration-input");
            let mut input = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            std::io::copy(&mut &source, &mut input)?;
            input.sync_all()?;
            drop(input);
            target.load_snapshot(&path)?;
            if compact_history {
                target.compact_history = true;
            }
            fs::remove_file(path)?;
            let edits = select(target.query())?;
            if !edits.is_empty() {
                target.commit(target.query().revision(), edits)?;
            }
            target.save()
        })();
        if result.is_err() {
            let root = target.root.clone();
            drop(target);
            for name in [".migration-input", "state.lock"] {
                let _ = fs::remove_file(root.join(name));
            }
            let _ = fs::remove_dir(root);
        }
        result
    }

    fn pending_path(&self) -> PathBuf {
        let id = self.model.revision().to_string().replace(':', "-");
        self.root.join(format!(".state-{id}.pending"))
    }
}

fn checksum(raw: &str) -> String {
    hex_digest(&Sha256::digest(raw.as_bytes()).into())
}

fn lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("state.lock"))?;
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
        let unsupported = original.replacen("\"schema\":1", "\"schema\":99", 1);
        fs::write(&file, &unsupported).unwrap();
        assert!(matches!(
            Project::open(&root),
            Err(Error::UnsupportedSchema(99))
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), unsupported);
        let mut bad: Envelope = serde_json::from_str(&original).unwrap();
        bad.sha256 = "0".repeat(64);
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
    fn compact_copy_preserves_both_branches_and_original_bytes() {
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
        let copied = Project::compact_history_copy(&original, &target).unwrap();
        assert_eq!(fs::read(original.join(SNAPSHOT)).unwrap(), old);
        assert!(Project::compact_history_copy(&original, &target).is_err());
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
        let envelope: Envelope = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(envelope.schema, COMPACT_SCHEMA);
        let mut payload: serde_json::Value = serde_json::from_str(envelope.payload.get()).unwrap();
        payload["model"]["undo"][0]["properties"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!([["dangling", 1], true]));
        let raw = serde_json::to_string(&payload).unwrap();
        let malformed = Envelope {
            schema: COMPACT_SCHEMA,
            sha256: checksum(&raw),
            payload: RawValue::from_string(raw).unwrap(),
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
