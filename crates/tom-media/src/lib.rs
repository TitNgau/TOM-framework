//! Finite media Provider and Runtime. The authority Model does not depend on media adapters.
#![forbid(unsafe_code)]

pub mod continuous;
pub mod device;
mod ffmpeg;
pub mod general;
mod process;
#[cfg(unix)]
pub mod production;
mod render;

pub use ffmpeg::{BoundFile, Ffmpeg};
pub use render::{
    AudioUse, Composition, RgbaOverlay, VisualUse, render, render_tracks, render_with_overlays,
    write_linear_rgba25,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tom_core::{Span, Time};

pub const BLOCK: usize = 4096;
pub const MAX_FRAME_BYTES: usize = 1920 * 1080 * 3;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Time(tom_core::Error),
    Unsupported(&'static str),
    Invalid(String),
    Replaced,
    Limit,
    Cancelled,
    Timeout,
    Backend,
    PublicationUncertain(io::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Time(e) => e.fmt(f),
            Self::Unsupported(s) => write!(f, "unsupported: {s}"),
            Self::Invalid(s) => write!(f, "invalid media: {s}"),
            Self::Replaced => f.write_str("resource content changed"),
            Self::Limit => f.write_str("media resource limit exceeded"),
            Self::Cancelled => f.write_str("media operation cancelled"),
            Self::Timeout => f.write_str("media operation deadline exceeded"),
            Self::PublicationUncertain(error) => write!(
                f,
                "output visible, directory synchronization uncertain: {error}"
            ),
            Self::Backend => f.write_str("media backend failed or returned incomplete data"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<tom_core::Error> for Error {
    fn from(e: tom_core::Error) -> Self {
        Self::Time(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    deadline: Option<std::time::Instant>,
    parent: Option<Arc<Cancel>>,
}
impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
    pub fn with_timeout(timeout: std::time::Duration) -> Result<Self> {
        Ok(Self {
            deadline: Some(
                std::time::Instant::now()
                    .checked_add(timeout)
                    .ok_or(Error::Limit)?,
            ),
            ..Self::default()
        })
    }
    /// Cancellation propagates to a child while the child can stop independently.
    pub fn child(&self) -> Self {
        Self {
            parent: Some(Arc::new(self.clone())),
            ..Self::default()
        }
    }

    pub fn check(&self) -> Result<()> {
        if let Some(parent) = &self.parent {
            parent.check()?;
        }
        if self.flag.load(Ordering::Relaxed) {
            Err(Error::Cancelled)
        } else if self
            .deadline
            .is_some_and(|instant| std::time::Instant::now() >= instant)
        {
            Err(Error::Timeout)
        } else {
            Ok(())
        }
    }
}

/// Local member selection in a bound container.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub stream: u32,
    pub channel: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    pub rate: u32,
    pub samples: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Visual {
    pub width: u32,
    pub height: u32,
    /// Each boundary is the actual presentation time, with one final exclusive end.
    pub boundaries: Vec<Time>,
}
impl Visual {
    pub fn bytes(&self) -> Result<usize> {
        let count = u64::from(self.width) * u64::from(self.height);
        if count == 0 || count > (MAX_FRAME_BYTES / 3) as u64 {
            return Err(Error::Limit);
        }
        Ok(count as usize * 3)
    }

    pub fn index(&self, time: Time) -> Result<usize> {
        let i = self.boundaries.partition_point(|&edge| edge <= time);
        if i == 0 || i == self.boundaries.len() {
            return Err(Error::Invalid("outside frame range".into()));
        }
        Ok(i - 1)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Format {
    Audio(Audio),
    Visual(Visual),
}

/// Portable evidence excludes path, stream index and local ObjectRef; RGB/PCM domains differ.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub domain: String,
    pub digest: String,
    pub format: Format,
}

pub struct Frame {
    pub interval: Span,
    pub rgb: Vec<u8>,
}

/// Any provider can serve finite audio blocks and frames under the same rules.
pub trait Provider {
    fn identity(&self, member: Member, cancel: &Cancel) -> Result<Identity>;
    fn audio(
        &self,
        member: Member,
        samples: Range<u64>,
        rate: u32,
        cancel: &Cancel,
    ) -> Result<Box<dyn AudioBlocks + '_>>;
    fn frame(&self, member: Member, time: Time, cancel: &Cancel) -> Result<Frame>;
}

/// An ended stream returns zero. Each call returns the number of valid mono samples.
pub trait AudioBlocks {
    fn read(&mut self, dst: &mut [i16]) -> Result<usize>;
}
