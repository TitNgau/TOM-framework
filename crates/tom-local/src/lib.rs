//! Local F1 adapter for PCM binding and atomic directory-backed checkpoints.

#![forbid(unsafe_code)]

mod media;
mod original;
pub use original::{FileStamp, OriginalBinding};
mod pcm;
mod store;

pub use pcm::{hex_digest, inspect_pcm};
pub use store::{MediaBinding, OpenTimings, Project, ProjectPolicy};

use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Core(tom_core::Error),
    Io(io::Error),
    InvalidSnapshot,
    UnsupportedSchema(u32),
    UnsupportedMinor(u32),
    UnsupportedFormat,
    ResourceLimit,
    WriterMoved,
    PublishUncertain(io::Error),
    Busy,
    UnboundResource,
    InvalidBindingPath,
    ResourceMismatch,
    OriginalSourceChanged,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::InvalidSnapshot => f.write_str("snapshot is damaged or violates its schema"),
            Self::UnsupportedFormat => {
                f.write_str("unsupported project format; expected tom.project")
            }
            Self::ResourceLimit => f.write_str("project resource budget exceeded"),
            Self::WriterMoved => f.write_str(
                "project writer root differs; create an explicit fork from the original",
            ),
            Self::PublishUncertain(error) => {
                write!(f, "checkpoint replaced, directory sync uncertain: {error}")
            }
            Self::UnsupportedSchema(version) => write!(f, "unsupported snapshot major {version}"),
            Self::UnsupportedMinor(version) => write!(f, "unsupported snapshot minor {version}"),
            Self::Busy => f.write_str("project directory already has a writer"),
            Self::UnboundResource => f.write_str("Audio version has no local PCM binding"),
            Self::InvalidBindingPath => f.write_str("local PCM binding requires a UTF-8 path"),
            Self::OriginalSourceChanged => {
                f.write_str("original media binding changed or its evidence does not match")
            }
            Self::ResourceMismatch => {
                f.write_str("PCM content length or digest differs from the bound Audio version")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Core(error) => Some(error),
            Self::Io(error) | Self::PublishUncertain(error) => Some(error),
            _ => None,
        }
    }
}

impl From<tom_core::Error> for Error {
    fn from(value: tom_core::Error) -> Self {
        Self::Core(value)
    }
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
