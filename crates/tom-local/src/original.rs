use crate::{Error, Project, Result, hex_digest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
};
use tom_core::{
    Edit, ObjectRef, ObjectVersion, Revision,
    original::{OriginalMedia, OriginalSignal},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileStamp {
    pub bytes: u64,
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    pub fn read(metadata: &Metadata) -> Result<Self> {
        if !metadata.is_file() {
            return Err(Error::InvalidBindingPath);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                bytes: metadata.len(),
                device: metadata.dev(),
                inode: metadata.ino(),
                modified: (metadata.mtime(), metadata.mtime_nsec()),
                changed: (metadata.ctime(), metadata.ctime_nsec()),
            })
        }
        #[cfg(not(unix))]
        Err(Error::InvalidBindingPath)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalBinding {
    pub path: PathBuf,
    pub stamp: FileStamp,
}

impl OriginalBinding {
    pub fn open(&self) -> Result<File> {
        if !self.path.is_absolute() || self.path.canonicalize()? != self.path {
            return Err(Error::InvalidBindingPath);
        }
        let file = File::open(&self.path)?;
        self.verify_open(&file)?;
        Ok(file)
    }

    pub fn verify_open(&self, file: &File) -> Result<()> {
        if FileStamp::read(&file.metadata()?)? != self.stamp
            || FileStamp::read(&self.path.metadata()?)? != self.stamp
        {
            return Err(Error::OriginalSourceChanged);
        }
        Ok(())
    }
}

impl Project {
    /// Local runtime receipts are owned by this writer, outside the logical snapshot.
    pub fn production_receipts(&self, create: bool) -> Result<PathBuf> {
        let directory = self.root.join("production-receipts");
        if create {
            match fs::create_dir(&directory) {
                Ok(()) => {
                    File::open(&self.root)?.sync_all()?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        match directory.symlink_metadata() {
            Ok(meta) if !meta.is_dir() => return Err(Error::InvalidBindingPath),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => {}
            Err(error) => return Err(error.into()),
        }
        Ok(directory)
    }

    pub fn original(&self, key: &ObjectRef) -> Result<(&OriginalMedia, &OriginalBinding)> {
        let Some(ObjectVersion::Original(object)) = self.query().object(key) else {
            return Err(tom_core::Error::MissingReference.into());
        };
        let binding = self
            .originals
            .get(key)
            .ok_or(Error::OriginalSourceChanged)?;
        Ok((object, binding))
    }

    /// Publish an already verified immutable description and its bounded index.
    pub fn register_original(
        &mut self,
        expected: Revision,
        object: OriginalMedia,
        binding: OriginalBinding,
        index: &[u8],
    ) -> Result<Revision> {
        if self.query().revision() != expected {
            return Err(tom_core::Error::Conflict.into());
        }
        if object.source_bytes != binding.stamp.bytes {
            return Err(Error::OriginalSourceChanged);
        }
        binding.open()?;
        match &object.signal {
            OriginalSignal::Visual(visual) => {
                if <[u8; 32]>::from(Sha256::digest(index)) != visual.index_sha256 {
                    return Err(Error::OriginalSourceChanged);
                }
                self.publish_original_index(visual.index_sha256, index)?;
            }
            OriginalSignal::Audio(_) if !index.is_empty() => {
                return Err(Error::OriginalSourceChanged);
            }
            OriginalSignal::Audio(_) => {}
        }
        let key = object.key;
        let revision = self.model.commit(
            expected,
            [Edit::RegisterObject(ObjectVersion::Original(Box::new(
                object,
            )))],
        )?;
        self.originals.insert(key, binding);
        Ok(revision)
    }

    /// Rebind a compatible original using the digest proved by the authorized Provider.
    pub fn rebind_original(
        &mut self,
        key: &ObjectRef,
        source_sha256: [u8; 32],
        binding: OriginalBinding,
    ) -> Result<()> {
        let (original, _) = self.original(key)?;
        if original.evidence.container_sha256 != source_sha256
            || original.source_bytes != binding.stamp.bytes
        {
            return Err(Error::OriginalSourceChanged);
        }
        binding.open()?;
        self.originals.insert(*key, binding);
        Ok(())
    }

    pub fn read_original_index(&self, digest: [u8; 32], budget: u64) -> Result<Vec<u8>> {
        let file = File::open(self.original_index_root()?.join(hex_digest(&digest)))?;
        let mut bytes = Vec::new();
        file.take(budget.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > budget {
            return Err(Error::ResourceLimit);
        }
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
            return Err(Error::OriginalSourceChanged);
        }
        Ok(bytes)
    }

    pub(super) fn fork_original_indexes(&self, to: &Project) -> Result<()> {
        let root = self.root.join("original-index");
        if !root.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(self.original_index_root()?)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let name = entry.file_name();
                if name.to_str().is_some_and(|name| {
                    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
                }) {
                    fs::hard_link(entry.path(), to.original_index_root()?.join(name))?;
                }
            }
        }
        Ok(())
    }

    fn original_index_root(&self) -> Result<PathBuf> {
        let root = self.root.join("original-index");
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

    fn publish_original_index(&self, digest: [u8; 32], bytes: &[u8]) -> Result<()> {
        let root = self.original_index_root()?;
        let path = root.join(hex_digest(&digest));
        if path.exists() {
            return self
                .read_original_index(digest, bytes.len() as u64)
                .map(|_| ());
        }
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::ResourceLimit)?;
        let pending = root.join(format!(".index-{:032x}", u128::from_be_bytes(nonce)));
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&pending)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::hard_link(&pending, path)?;
            File::open(root)?.sync_all()?;
            Ok(())
        })();
        let _ = fs::remove_file(pending);
        result
    }
}
