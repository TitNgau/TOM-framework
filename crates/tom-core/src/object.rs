use crate::{AudioVersion, CompositeSpec, Error, Result, TextVersion, Time, VisualVersion};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    num::{NonZeroU64, NonZeroU128},
    str::FromStr,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IssuerId(NonZeroU128);

impl IssuerId {
    pub(crate) fn from_value(value: u128) -> Result<Self> {
        NonZeroU128::new(value).map(Self).ok_or(Error::InvalidId)
    }
}

impl fmt::Display for IssuerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

fn parse_hex(s: &str) -> Result<NonZeroU128> {
    if s.len() != 32
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::InvalidId);
    }
    NonZeroU128::new(u128::from_str_radix(s, 16).map_err(|_| Error::InvalidId)?)
        .ok_or(Error::InvalidId)
}

impl FromStr for IssuerId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        parse_hex(s).map(Self)
    }
}

impl TryFrom<String> for IssuerId {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl From<IssuerId> for String {
    fn from(id: IssuerId) -> Self {
        id.to_string()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ObjectId {
    issuer: IssuerId,
    id: NonZeroU128,
}

impl ObjectId {
    pub fn new(issuer: IssuerId, id: u128) -> Result<Self> {
        Ok(Self {
            issuer,
            id: NonZeroU128::new(id).ok_or(Error::InvalidId)?,
        })
    }

    pub fn issuer(self) -> IssuerId {
        self.issuer
    }

    pub fn local_id(self) -> u128 {
        self.id.get()
    }

    pub fn at(self, version: u64) -> Result<ObjectRef> {
        Ok(ObjectRef {
            identity: self,
            version: NonZeroU64::new(version).ok_or(Error::InvalidId)?,
        })
    }
}

/// One immutable version in the authority's shared Object identity domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ObjectRef {
    identity: ObjectId,
    version: NonZeroU64,
}

impl ObjectRef {
    pub fn identity(self) -> ObjectId {
        self.identity
    }

    pub fn version(self) -> u64 {
        self.version.get()
    }
}

impl fmt::Display for ObjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{:032x}@{}",
            self.identity.issuer, self.identity.id, self.version
        )
    }
}

impl FromStr for ObjectRef {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let (issuer, rest) = s.split_once(':').ok_or(Error::InvalidId)?;
        let (id, version) = rest.split_once('@').ok_or(Error::InvalidId)?;
        if version.starts_with('0') || !version.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidId);
        }
        ObjectId {
            issuer: issuer.parse()?,
            id: parse_hex(id)?,
        }
        .at(version.parse().map_err(|_| Error::InvalidId)?)
    }
}

impl TryFrom<String> for ObjectRef {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl From<ObjectRef> for String {
    fn from(key: ObjectRef) -> Self {
        key.to_string()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObjectKind {
    Audio,
    Visual,
    Text,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObjectVersion {
    Audio(AudioVersion),
    Visual(VisualVersion),
    Text(TextVersion),
    Composite(CompositeSpec),
    Media(Box<crate::media::MediaObject>),
    Original(Box<crate::original::OriginalMedia>),
}

impl ObjectVersion {
    pub fn key(&self) -> &ObjectRef {
        match self {
            Self::Audio(value) => &value.key,
            Self::Visual(value) => &value.key,
            Self::Text(value) => &value.key,
            Self::Composite(value) => &value.key,
            Self::Media(value) => &value.key,
            Self::Original(value) => &value.key,
        }
    }

    pub fn kind(&self) -> Option<ObjectKind> {
        match self {
            Self::Audio(_) => Some(ObjectKind::Audio),
            Self::Visual(_) => Some(ObjectKind::Visual),
            Self::Text(_) => Some(ObjectKind::Text),
            Self::Composite(_) => None,
            Self::Media(value) => Some(value.signal.kind()),
            Self::Original(value) => Some(value.kind()),
        }
    }

    /// Intrinsic duration in the content domain, if one exists.
    pub fn duration(&self) -> Result<Option<Time>> {
        match self {
            Self::Audio(audio) => audio.pcm.duration().map(Some),
            Self::Visual(visual) => Ok(visual.boundaries.last().copied()),
            Self::Text(_) | Self::Composite(_) => Ok(None),
            Self::Media(value) => value.signal.duration(),
            Self::Original(value) => value.duration(),
        }
    }

    pub fn audio_shape(&self) -> Option<(u32, u64)> {
        match self {
            Self::Audio(audio) => Some((audio.pcm.sample_rate, audio.pcm.frames)),
            Self::Media(media) => match media.signal {
                crate::media::Signal::Audio(audio) => Some((audio.format.rate, audio.frames)),
                _ => None,
            },
            Self::Original(media) => match media.signal {
                crate::original::OriginalSignal::Audio(audio) => {
                    Some((audio.format.rate, audio.frames))
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub fn visual_extent(&self) -> Option<(u32, u32, u64, Option<Time>)> {
        if let Self::Original(media) = self
            && let crate::original::OriginalSignal::Visual(visual) = &media.signal
        {
            return Some((visual.width, visual.height, visual.frames, visual.duration));
        }
        self.visual_shape().map(|(w, h, grid)| {
            (
                w,
                h,
                grid.len().saturating_sub(1) as u64,
                grid.last().copied(),
            )
        })
    }

    pub fn visual_shape(&self) -> Option<(u32, u32, &[Time])> {
        match self {
            Self::Visual(visual) => Some((visual.width, visual.height, &visual.boundaries)),
            Self::Media(media) => match &media.signal {
                crate::media::Signal::Visual(visual) => {
                    Some((visual.width, visual.height, &visual.boundaries))
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        match self {
            Self::Audio(audio) => {
                crate::types::check_id(&audio.resource)?;
                audio.pcm.byte_len()?;
                Ok(())
            }
            Self::Visual(visual) => visual.validate(),
            Self::Text(text) => text.validate(),
            Self::Composite(spec) => spec.domain.validate(),
            Self::Media(value) => value.validate(),
            Self::Original(value) => value.validate(),
        }
    }
}
