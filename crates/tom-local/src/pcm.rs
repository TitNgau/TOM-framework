use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};
use tom_core::{AudioVersion, ObjectRef, Pcm};

/// Read an actual mono S16LE PCM file and construct metadata for registration.
/// The caller supplies the sample rate because raw PCM has no header.
pub fn inspect_pcm(
    key: ObjectRef,
    resource: impl Into<String>,
    path: impl AsRef<Path>,
    sample_rate: u32,
) -> Result<AudioVersion> {
    let file = open_pcm(path.as_ref())?;
    let len = file.metadata()?.len();
    if len % 2 != 0 {
        return Err(Error::ResourceMismatch);
    }
    let pcm = Pcm {
        sample_rate,
        frames: len / 2,
    };
    pcm.byte_len()?;
    Ok(AudioVersion {
        key,
        resource: resource.into(),
        pcm,
        sha256: hash_exact(file, len)?,
    })
}

pub(crate) fn verify_pcm(version: &AudioVersion, path: &Path) -> Result<[u8; 32]> {
    let digest = hash_exact(open_pcm(path)?, version.pcm.byte_len()?)?;
    if digest != version.sha256 {
        return Err(Error::ResourceMismatch);
    }
    Ok(digest)
}

fn open_pcm(path: &Path) -> Result<File> {
    if !path.metadata()?.is_file() {
        return Err(Error::ResourceMismatch);
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::ResourceMismatch);
    }
    Ok(file)
}

fn hash_exact(mut file: File, expected: u64) -> Result<[u8; 32]> {
    let mut buffer = [0; 16 * 1024];
    let mut length = 0u64;
    let mut hasher = Sha256::new();
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        length = length
            .checked_add(count as u64)
            .ok_or(Error::ResourceMismatch)?;
        if length > expected {
            return Err(Error::ResourceMismatch);
        }
        hasher.update(&buffer[..count]);
    }
    if length != expected {
        return Err(Error::ResourceMismatch);
    }
    Ok(hasher.finalize().into())
}

/// Lowercase SHA-256 representation used in the CLI and snapshot envelopes.
pub fn hex_digest(digest: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(64);
    for value in digest {
        write!(text, "{value:02x}").expect("writing to String is infallible");
    }
    text
}
