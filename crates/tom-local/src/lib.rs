//! Local F1 adapter for PCM binding and atomic directory-backed checkpoints.

#![forbid(unsafe_code)]

mod pcm;
mod store;

pub use pcm::{hex_digest, inspect_pcm};
pub use store::{MediaBinding, OpenTimings, Project};

use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Core(tom_core::Error),
    Io(io::Error),
    InvalidSnapshot,
    UnsupportedSchema(u32),
    Busy,
    UnboundResource,
    InvalidBindingPath,
    ResourceMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::InvalidSnapshot => f.write_str("snapshot is damaged or violates its schema"),
            Self::UnsupportedSchema(version) => write!(f, "unsupported snapshot schema {version}"),
            Self::Busy => f.write_str("project directory already has a writer"),
            Self::UnboundResource => f.write_str("Audio version has no local PCM binding"),
            Self::InvalidBindingPath => f.write_str("local PCM binding requires a UTF-8 path"),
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
            Self::Io(error) => Some(error),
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
