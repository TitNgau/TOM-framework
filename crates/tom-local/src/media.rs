use crate::{Error, Project, Result, hex_digest};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use tom_core::{Edit, ObjectRef, ObjectVersion, Revision, media::MediaObject};

impl Project {
    /// Storage for canonical finite media. Paths are authority-relative on disk.
    pub fn media_storage(&self) -> Result<PathBuf> {
        let root = self.root.join("media");
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        if !root.symlink_metadata()?.is_dir() {
            return Err(Error::InvalidBindingPath);
        }
        Ok(root)
    }

    pub fn canonical_media_path(&self, key: &ObjectRef) -> Result<PathBuf> {
        let query = self.query();
        let Some(ObjectVersion::Media(value)) = query.object(key) else {
            return Err(tom_core::Error::MissingReference.into());
        };
        let path = self.media_storage()?.join(hex_digest(&value.sha256));
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file() || metadata.len() != value.signal.byte_len()? {
            return Err(Error::ResourceMismatch);
        }
        Ok(path)
    }

    /// Projected logical bytes of distinct canonical files after adding the given records.
    /// Retained or orphaned canonical files still occupy disk. Staging is accounted separately.
    pub fn canonical_media_bytes_after<'a>(
        &self,
        additions: impl IntoIterator<Item = &'a MediaObject>,
    ) -> Result<u64> {
        let mut names = BTreeSet::new();
        let mut total = 0u64;
        for entry in fs::read_dir(self.media_storage()?)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| {
                name.len() == 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            }) else {
                continue;
            };
            let metadata = entry.metadata()?;
            if !metadata.is_file() {
                return Err(Error::ResourceMismatch);
            }
            total = total
                .checked_add(metadata.len())
                .ok_or(Error::ResourceLimit)?;
            names.insert(name.to_owned());
        }
        for value in additions {
            if names.insert(hex_digest(&value.sha256)) {
                total = total
                    .checked_add(value.signal.byte_len()?)
                    .ok_or(Error::ResourceLimit)?;
            }
        }
        Ok(total)
    }

    /// Publish file and metadata under one writer lease. The staging file is owned by the caller.
    /// Reopening a checkpoint never schedules replacement computation.
    pub fn register_canonical_media(
        &mut self,
        expected: Revision,
        value: MediaObject,
        staged: &Path,
        check: impl FnMut() -> tom_core::Result<()>,
    ) -> Result<Revision> {
        if self.query().revision() != expected {
            return Err(tom_core::Error::Conflict.into());
        }
        let files = self.publish_canonical_batch(&[(&value, staged)])?;
        let revision = self.model.commit_ingress_checked(
            expected,
            [Edit::RegisterObject(ObjectVersion::Media(Box::new(value)))],
            check,
        )?;
        files.keep();
        Ok(revision)
    }

    pub(super) fn publish_canonical_batch(
        &self,
        resources: &[(&MediaObject, &Path)],
    ) -> Result<CanonicalPublication> {
        let mut publication = CanonicalPublication::default();
        if resources.is_empty() {
            return Ok(publication);
        }
        let base = self.media_storage()?;
        for (value, staged) in resources {
            if staged.file_name().is_none_or(|name| name != "content")
                || staged.parent().is_none_or(|root| {
                    root.parent() != Some(&base)
                        || !root.symlink_metadata().is_ok_and(|meta| meta.is_dir())
                })
                || !staged.symlink_metadata()?.is_file()
                || staged.metadata()?.len() != value.signal.byte_len()?
            {
                return Err(Error::ResourceMismatch);
            }
            let target = base.join(hex_digest(&value.sha256));
            match fs::hard_link(staged, &target) {
                Ok(()) => publication.created.push(target),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let before = staged.metadata()?;
                    let after = target.symlink_metadata()?;
                    if !after.is_file() || before.len() != after.len() {
                        return Err(Error::ResourceMismatch);
                    }
                    if !same_file(&before, &after) {
                        verify_canonical_media(&target, value)?;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        File::open(&base)?.sync_all()?;
        Ok(publication)
    }

    pub(super) fn recover_media_staging(&self) -> Result<()> {
        let root = self.root.join("media");
        if !root.exists() {
            return Ok(());
        }
        let root = self.media_storage()?;
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let filename = entry.file_name();
            let name = filename.to_str().unwrap_or_default();
            if entry.file_type()?.is_dir()
                && name
                    .strip_prefix("pending-")
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }

    pub(super) fn fork_media(&self, destination: &Self) -> Result<()> {
        let base = self.root.join("media");
        let mut to = None;
        for value in self.query().retained_media() {
            let name = hex_digest(&value.sha256);
            let from = base.join(&name);
            if !from.exists() {
                continue;
            }
            if to.is_none() {
                to = Some(destination.media_storage()?);
            }
            let target = to.as_ref().unwrap().join(&name);
            if target.exists() {
                continue;
            }
            // Fork copies bytes to the new writable authority, including across volumes.
            verify_canonical_media(&from, value)?;
            fs::copy(from, target)?;
        }
        if let Some(to) = to {
            File::open(to)?.sync_all()?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct CanonicalPublication {
    created: Vec<PathBuf>,
}

impl CanonicalPublication {
    pub(super) fn keep(mut self) {
        self.created.clear();
    }
}

impl Drop for CanonicalPublication {
    fn drop(&mut self) {
        for path in &self.created {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
#[cfg(not(unix))]
fn same_file(_a: &fs::Metadata, _b: &fs::Metadata) -> bool {
    false
}

fn verify_canonical_media(path: &Path, value: &MediaObject) -> Result<()> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() != value.signal.byte_len()? {
        return Err(Error::ResourceMismatch);
    }
    let mut buffer = [0u8; 64 * 1024];
    let mut hash = Sha256::new();
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    if <[u8; 32]>::from(hash.finalize()) != value.sha256 {
        return Err(Error::ResourceMismatch);
    }
    Ok(())
}
