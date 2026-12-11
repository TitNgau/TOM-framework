//! Durable output publication intents for idempotent retry after reopening.
use crate::{Error, Result, session::output_path};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tom_local::Project;
use tom_media::production::pipeline::StagedOutput;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
}
impl Identity {
    fn read(path: &Path) -> Result<Self> {
        let file = path.symlink_metadata()?;
        if !file.is_file() {
            return Err(Error::Denied);
        }
        Ok(Self {
            device: file.dev(),
            inode: file.ino(),
            bytes: file.len(),
            modified: (file.mtime(), file.mtime_nsec()),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    request: [u8; 32],
    destination: PathBuf,
    source: Identity,
}

pub(super) fn published(project: &Project, root: &Path, name: &str) -> Result<Option<[u8; 32]>> {
    tom_core::computation::identifier(name)?;
    let directory = project.production_receipts(false)?;
    let path = directory.join(format!("{name}.json"));
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc_no_follow())
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut data = Vec::new();
    file.take(4097).read_to_end(&mut data)?;
    if data.len() > 4096 {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    let intent: Intent = serde_json::from_slice(&data)?;
    let relative = intent.destination.to_str().ok_or(Error::Denied)?;
    if intent.version != 1 {
        return Err(Error::ContractMismatch);
    }
    let target = output_path(root, relative)?;
    match Identity::read(&target) {
        Ok(identity) if identity == intent.source => Ok(Some(intent.request)),
        Ok(_) => Err(tom_media::Error::Replaced.into()),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// Retained in the Runtime adapter. Final receipts never name arbitrary tool or input paths.
fn libc_no_follow() -> i32 {
    // O_NOFOLLOW is supplied by the worker boundary to keep the SDK safe Rust.
    tom_media::production::no_follow_flag()
}

pub(super) fn write(
    project: &Project,
    root: &Path,
    name: &str,
    request: [u8; 32],
    output: &StagedOutput,
    max_receipts: usize,
) -> Result<()> {
    tom_core::computation::identifier(name)?;
    let destination = output
        .target
        .strip_prefix(root)
        .map_err(|_| Error::Denied)?;
    let intent = Intent {
        version: 1,
        request,
        destination: destination.into(),
        source: Identity::read(&output.file)?,
    };
    let directory = project.production_receipts(true)?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| Error::invalid("receipt identity"))?;
    let pending = directory.join(format!(".{:032x}.pending", u128::from_be_bytes(nonce)));
    let final_path = directory.join(format!("{name}.json"));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)?;
        file.write_all(&serde_json::to_vec(&intent)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, final_path)?;
        let oldest = fs::read_dir(&directory)?.filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let label = name.to_str()?.strip_suffix(".json")?;
            tom_core::computation::identifier(label).ok()?;
            let detail = entry.metadata().ok()?;
            detail
                .is_file()
                .then(|| (detail.modified().ok(), entry.path()))
        });
        let mut records = oldest.collect::<Vec<_>>();
        records.sort_unstable();
        let removes = records.len().saturating_sub(max_receipts);
        for (_, path) in records.into_iter().take(removes) {
            fs::remove_file(path)?;
        }
        File::open(&directory)?.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(pending);
    result
}
