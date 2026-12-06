use crate::{Error, Result, Span, Time};
use serde::{Deserialize, Serialize};

macro_rules! version_reference {
    ($(#[$attribute:meta])* $name:ident) => {
        $(#[$attribute])*
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
        #[serde(try_from = "(String, u64)", into = "(String, u64)")]
        pub struct $name(String, u64);

        impl $name {
            pub fn new(id: impl Into<String>, version: u64) -> Result<Self> {
                Self::try_from((id.into(), version))
            }

            pub fn id(&self) -> &str {
                &self.0
            }

            pub fn version(&self) -> u64 {
                self.1
            }
        }

        impl TryFrom<(String, u64)> for $name {
            type Error = Error;

            fn try_from((id, version): (String, u64)) -> Result<Self> {
                check_id(&id)?;
                if version == 0 {
                    return Err(Error::InvalidId);
                }
                Ok(Self(id, version))
            }
        }

        impl From<$name> for (String, u64) {
            fn from(reference: $name) -> Self {
                (reference.0, reference.1)
            }
        }
    };
}

pub(crate) fn check_id(id: &str) -> Result<()> {
    if id.trim().is_empty() {
        return Err(Error::InvalidId);
    }
    Ok(())
}

version_reference!(
    /// Identifies an immutable Object version.
    ObjectRef
);
version_reference!(
    /// Identifies an independently versioned Property.
    PropertyRef
);
version_reference!(
    /// Identifies an immutable expression independently of media.
    PromptRef
);
version_reference!(
    /// Identifies a versioned Operation capability. F1 has no executor.
    OperationRef
);

/// F1 Audio port format: mono signed sixteen-bit little-endian PCM, no header.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Pcm {
    pub sample_rate: u32,
    pub frames: u64,
}

impl Pcm {
    pub fn duration(self) -> Result<Time> {
        if self.frames == 0 || self.sample_rate == 0 {
            return Err(Error::InvalidFormat);
        }
        Time::new(
            i64::try_from(self.frames).map_err(|_| Error::Overflow)?,
            i64::from(self.sample_rate),
        )
    }

    pub fn byte_len(self) -> Result<u64> {
        self.duration()?;
        self.frames.checked_mul(2).ok_or(Error::Overflow)
    }
}

/// Immutable Audio metadata. Its resource is logical; bindings live in the adapter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AudioVersion {
    pub key: ObjectRef,
    pub resource: String,
    pub pcm: Pcm,
    pub sha256: [u8; 32],
}

/// Immutable Visual data, optionally sequenced by successive presentation times.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VisualVersion {
    pub key: ObjectRef,
    pub resource: String,
    pub width: u32,
    pub height: u32,
    /// Presentation times followed by the exclusive end.
    pub boundaries: Vec<Time>,
    pub sha256: [u8; 32],
}

impl VisualVersion {
    pub(crate) fn validate(&self) -> Result<()> {
        check_id(&self.resource)?;
        if self.width == 0
            || self.height == 0
            || self.boundaries.len() < 2
            || self.boundaries.first() != Some(&Time::ZERO)
            || self.boundaries.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(Error::InvalidFormat);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Precision {
    Segment,
    Unspecified,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PropertyVersion {
    pub key: PropertyRef,
    pub text: String,
    pub provenance: String,
    pub precision: Precision,
}

/// A nonnegative, equal-duration, forward mapping from the source.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Use {
    pub object: ObjectRef,
    pub source: Span,
    pub target: Span,
}

impl Use {
    pub(crate) fn validate(&self, duration: Time) -> Result<()> {
        validate_source(self.source, duration)?;
        if self.target.start() < Time::ZERO || self.source.length()? != self.target.length()? {
            return Err(Error::IncompatibleRange);
        }
        Ok(())
    }
}

/// Provenance can exist without an exact media range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DescriptionScope {
    SourceOnly,
    Exact(Span),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Description {
    pub object: ObjectRef,
    pub property: PropertyRef,
    pub scope: DescriptionScope,
}

pub(crate) fn validate_source(span: Span, duration: Time) -> Result<()> {
    if span.is_empty() || span.start() < Time::ZERO || span.end() > duration {
        return Err(Error::IncompatibleRange);
    }
    Ok(())
}

/// Versioned, application-defined information and its declared representation.
/// The adapter validates the representation; Core owns identity and relations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OpenProperty {
    pub key: PropertyRef,
    pub representation: String,
    pub value: String,
}
