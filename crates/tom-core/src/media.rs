//! Format, timing and evidence for finite, native-precision media Objects.
use crate::{Error, ObjectKind, ObjectRef, Result, Time, computation::ComputationRef};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleFormat {
    S16Le,
    S24Le,
    S32Le,
    F32Le,
    F64Le,
}

impl SampleFormat {
    pub const fn bits(self) -> u8 {
        match self {
            Self::S16Le => 16,
            Self::S24Le => 24,
            Self::S32Le | Self::F32Le => 32,
            Self::F64Le => 64,
        }
    }

    pub const fn bytes(self) -> usize {
        self.bits() as usize / 8
    }

    pub const fn floating(self) -> bool {
        matches!(self, Self::F32Le | Self::F64Le)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioFormat {
    pub sample: SampleFormat,
    pub valid_bits: u8,
    pub rate: u32,
}

impl AudioFormat {
    pub fn validate(self) -> Result<()> {
        if self.rate == 0
            || self.valid_bits == 0
            || self.valid_bits > self.sample.bits()
            || (self.sample.floating() && self.valid_bits != self.sample.bits())
        {
            return Err(Error::InvalidFormat);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSignal {
    pub format: AudioFormat,
    pub frames: u64,
}

impl AudioSignal {
    pub fn duration(self) -> Result<Time> {
        self.format.validate()?;
        if self.frames == 0 {
            return Err(Error::InvalidFormat);
        }
        Time::new(
            i64::try_from(self.frames).map_err(|_| Error::Overflow)?,
            i64::from(self.format.rate),
        )
    }

    pub fn byte_len(self) -> Result<u64> {
        self.duration()?;
        self.frames
            .checked_mul(self.format.sample.bytes() as u64)
            .ok_or(Error::Overflow)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    Rgb8,
    Rgba8,
    Rgba16Le,
}

impl PixelFormat {
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Rgb8 => 3,
            Self::Rgba8 => 4,
            Self::Rgba16Le => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alpha {
    Opaque,
    Straight,
    Premultiplied,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Color {
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub matrix: Option<String>,
    pub range: Option<String>,
    pub alpha: Alpha,
    /// Explains any explicit interpretation when source metadata is absent.
    pub interpretation: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualSignal {
    pub width: u32,
    pub height: u32,
    pub pixels: PixelFormat,
    pub color: Color,
    /// Stored clockwise presentation rotation in degrees.
    pub rotation: u16,
    /// Ordered elapsed presentation boundaries including the exclusive end.
    /// Empty describes exactly one static image with no intrinsic duration.
    pub boundaries: Vec<Time>,
}

impl VisualSignal {
    pub fn frame_count(&self) -> u64 {
        self.boundaries.len().saturating_sub(1).max(1) as u64
    }

    pub fn frame_bytes(&self) -> Result<u64> {
        if self.width == 0 || self.height == 0 || !matches!(self.rotation, 0 | 90 | 180 | 270) {
            return Err(Error::InvalidFormat);
        }
        u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .and_then(|n| n.checked_mul(self.pixels.bytes()))
            .ok_or(Error::Overflow)
    }

    pub fn byte_len(&self) -> Result<u64> {
        if (!self.boundaries.is_empty()
            && (self.boundaries.len() < 2 || self.boundaries[0] != Time::ZERO))
            || self.boundaries.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(Error::InvalidFormat);
        }
        self.frame_bytes()?
            .checked_mul(self.frame_count())
            .ok_or(Error::Overflow)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Audio(AudioSignal),
    Visual(VisualSignal),
}

impl Signal {
    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Audio(_) => ObjectKind::Audio,
            Self::Visual(_) => ObjectKind::Visual,
        }
    }

    pub fn byte_len(&self) -> Result<u64> {
        match self {
            Self::Audio(format) => format.byte_len(),
            Self::Visual(format) => format.byte_len(),
        }
    }

    pub fn duration(&self) -> Result<Option<Time>> {
        match self {
            Self::Audio(format) => format.duration().map(Some),
            Self::Visual(format) => Ok(format.boundaries.last().copied()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaStream {
    pub stream: u32,
    pub codec: String,
    pub source_start: Option<Time>,
    pub time_base: Option<Time>,
    pub channel_count: Option<u32>,
    pub channel_layout: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEvidence {
    pub provider: String,
    pub implementation: String,
    pub container: String,
    pub container_sha256: [u8; 32],
    pub stream: MediaStream,
    pub channel: Option<u32>,
    pub role: Option<String>,
    pub interpretation: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaOrigin {
    Source(SourceEvidence),
    Computed {
        implementation: String,
        inputs: Vec<ObjectRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        input_ranges: Vec<Option<crate::ContentRange>>,
        #[serde(default)]
        parameters: crate::computation::Parameters,
        usage: Option<ComputationRef>,
        configuration: Option<ComputationRef>,
        /// Digest of the complete submitted configuration and ranges.
        request_sha256: [u8; 32],
    },
}

/// A canonical resource and its immutable evidence. This supplies an Audio or Visual Object.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaObject {
    pub key: ObjectRef,
    pub signal: Signal,
    pub sha256: [u8; 32],
    pub origin: MediaOrigin,
    pub request_sha256: [u8; 32],
}

impl MediaObject {
    pub(crate) fn validate(&self) -> Result<()> {
        self.signal.byte_len()?;
        match &self.origin {
            MediaOrigin::Source(source) => {
                for field in [
                    &source.provider,
                    &source.implementation,
                    &source.container,
                    &source.stream.codec,
                    &source.interpretation,
                ] {
                    crate::types::check_id(field)?;
                    if field.len() > 512 {
                        return Err(Error::ResourceLimit);
                    }
                }
                match (&self.signal, source.channel, source.stream.channel_count) {
                    (Signal::Audio(_), Some(channel), Some(count)) if channel < count => {}
                    (Signal::Visual(_), None, None) => {}
                    _ => return Err(Error::InvalidFormat),
                }
            }
            MediaOrigin::Computed {
                implementation,
                inputs,
                input_ranges,
                parameters,
                usage,
                configuration,
                request_sha256,
            } => {
                crate::types::check_id(implementation)?;
                if inputs.is_empty()
                    || inputs.len() > 256
                    || (!input_ranges.is_empty() && input_ranges.len() != inputs.len())
                    || inputs.contains(&self.key)
                    || parameters.len() > 64
                    || usage.is_some() != configuration.is_some()
                    || *request_sha256 != self.request_sha256
                {
                    return Err(Error::InvalidFormat);
                }
            }
        }
        Ok(())
    }
}
