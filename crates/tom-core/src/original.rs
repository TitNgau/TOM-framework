//! Immutable interpretation of a source-backed Audio or Visual Object.
use crate::{
    Error, ObjectKind, ObjectRef, Result, Time,
    media::{AudioSignal, SourceEvidence},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualExtent {
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    /// The exclusive end, measured from the first display timestamp.
    pub duration: Option<Time>,
    pub constant_rate: Option<Time>,
    pub pixel_format: String,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    pub color_range: Option<String>,
    pub rotation: i32,
    /// Digest of the timestamp index, independent of container and decoded digests.
    pub index_sha256: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginalSignal {
    Audio(AudioSignal),
    Visual(Box<VisualExtent>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalMedia {
    pub key: ObjectRef,
    pub source_bytes: u64,
    pub evidence: SourceEvidence,
    pub signal: OriginalSignal,
}

impl OriginalMedia {
    pub fn kind(&self) -> ObjectKind {
        match self.signal {
            OriginalSignal::Audio(_) => ObjectKind::Audio,
            OriginalSignal::Visual(_) => ObjectKind::Visual,
        }
    }

    pub fn duration(&self) -> Result<Option<Time>> {
        match &self.signal {
            OriginalSignal::Audio(audio) => audio.duration().map(Some),
            OriginalSignal::Visual(visual) => Ok(visual.duration),
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.source_bytes == 0 {
            return Err(Error::InvalidFormat);
        }
        for value in [
            &self.evidence.provider,
            &self.evidence.implementation,
            &self.evidence.container,
            &self.evidence.stream.codec,
            &self.evidence.interpretation,
        ] {
            crate::types::check_id(value)?;
            if value.len() > 512 {
                return Err(Error::ResourceLimit);
            }
        }
        match &self.signal {
            OriginalSignal::Audio(audio) => {
                audio.byte_len()?;
                match (self.evidence.channel, self.evidence.stream.channel_count) {
                    (Some(channel), Some(count)) if channel < count => Ok(()),
                    _ => Err(Error::InvalidFormat),
                }
            }
            OriginalSignal::Visual(visual) => {
                if visual.width == 0
                    || visual.height == 0
                    || visual.frames == 0
                    || visual.duration.is_some_and(|end| end <= Time::ZERO)
                    || visual.duration.is_none() && visual.frames != 1
                    || visual.constant_rate.is_some_and(|rate| rate <= Time::ZERO)
                    || self.evidence.channel.is_some()
                    || self.evidence.stream.channel_count.is_some()
                {
                    return Err(Error::InvalidFormat);
                }
                crate::types::check_id(&visual.pixel_format)?;
                Ok(())
            }
        }
    }
}
