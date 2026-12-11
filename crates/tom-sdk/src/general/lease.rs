use crate::{Cancel, Error, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{Read, Seek, SeekFrom, Take},
    ops::Range,
    time::SystemTime,
};

#[derive(Eq, PartialEq)]
struct Stamp {
    bytes: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

fn stamp(meta: &Metadata) -> Result<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(Stamp {
        bytes: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

/// One verified open canonical file. Range calls address ordinal samples or frames.
/// An in-place modification observable through file metadata invalidates the lease.
pub struct MediaReadLease {
    file: File,
    stamp: Stamp,
    units: u64,
    unit_bytes: u64,
    sha256: [u8; 32],
}

impl MediaReadLease {
    pub(crate) fn open(
        file: File,
        units: u64,
        unit_bytes: u64,
        sha256: [u8; 32],
        cancel: &Cancel,
    ) -> Result<Self> {
        let before = stamp(&file.metadata()?)?;
        let bytes = units
            .checked_mul(unit_bytes)
            .ok_or(tom_core::Error::Overflow)?;
        if before.bytes != bytes
            || file_digest(&file, bytes, cancel)? != sha256
            || stamp(&file.metadata()?)? != before
        {
            return Err(tom_media::Error::Replaced.into());
        }
        Ok(Self {
            file,
            stamp: before,
            units,
            unit_bytes,
            sha256,
        })
    }

    pub fn verified_bytes(&self) -> u64 {
        self.stamp.bytes
    }
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    pub fn read_range(&mut self, range: Range<u64>, cancel: &Cancel) -> Result<Take<&mut File>> {
        let len = self.seek_range(range, cancel)?;
        Ok((&mut self.file).take(len))
    }

    pub(crate) fn into_range(mut self, range: Range<u64>, cancel: &Cancel) -> Result<Take<File>> {
        let len = self.seek_range(range, cancel)?;
        Ok(self.file.take(len))
    }

    fn seek_range(&mut self, range: Range<u64>, cancel: &Cancel) -> Result<u64> {
        cancel.check()?;
        if range.start >= range.end || range.end > self.units {
            return Err(Error::Core(tom_core::Error::IncompatibleRange));
        }
        if stamp(&self.file.metadata()?)? != self.stamp {
            return Err(tom_media::Error::Replaced.into());
        }
        self.file
            .seek(SeekFrom::Start(range.start * self.unit_bytes))?;
        Ok((range.end - range.start) * self.unit_bytes)
    }
}

pub(crate) fn file_digest(mut file: &File, limit: u64, cancel: &Cancel) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut chunk = [0; 64 * 1024];
    let mut remaining = limit;
    while remaining > 0 {
        cancel.check()?;
        let size = remaining.min(chunk.len() as u64) as usize;
        file.read_exact(&mut chunk[..size])?;
        hash.update(&chunk[..size]);
        remaining -= size as u64;
    }
    if file.read(&mut chunk[..1])? != 0 {
        return Err(tom_media::Error::Replaced.into());
    }
    Ok(hash.finalize().into())
}
