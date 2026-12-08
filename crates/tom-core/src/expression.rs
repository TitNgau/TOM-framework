use crate::types::check_id;
use crate::{Error, ObjectRef, OpenProperty, PropertyRef, Result, Span};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TextEncoding {
    Utf8,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextVersion {
    pub key: ObjectRef,
    pub origin: TextOrigin,
    pub encoding: TextEncoding,
    sha256: [u8; 32],
    scalars: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) content: Option<Arc<str>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum TextOrigin {
    Unspecified,
    Human { author: String },
    External { capability: String, receipt: String },
    Property { property: PropertyRef },
}

impl TextVersion {
    pub fn new(key: ObjectRef, content: impl Into<Arc<str>>, origin: TextOrigin) -> Result<Self> {
        let content = content.into();
        if content.len() > MAX_TEXT_BYTES {
            return Err(Error::ResourceLimit);
        }
        let version = Self {
            key,
            origin,
            encoding: TextEncoding::Utf8,
            sha256: Sha256::digest(content.as_bytes()).into(),
            scalars: content.chars().count() as u32,
            content: Some(content),
        };
        version.validate_origin()?;
        Ok(version)
    }

    pub fn scalar_count(&self) -> u32 {
        self.scalars
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    pub fn content(&self) -> Result<&str> {
        self.content.as_deref().ok_or(Error::MissingReference)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let content = self.content()?;
        if content.len() > MAX_TEXT_BYTES {
            return Err(Error::ResourceLimit);
        }
        if Sha256::digest(content.as_bytes())[..] != self.sha256
            || content.chars().count() != self.scalars as usize
        {
            return Err(Error::ImmutableVersion);
        }
        self.validate_origin()
    }

    fn validate_origin(&self) -> Result<()> {
        match &self.origin {
            TextOrigin::Human { author } => check_id(author),
            TextOrigin::External {
                capability,
                receipt,
            } => {
                check_id(capability)?;
                check_id(receipt)
            }
            TextOrigin::Property { .. } | TextOrigin::Unspecified => Ok(()),
        }
    }

    pub fn select(&self, start: u32, end: u32) -> Result<&str> {
        if start > end {
            return Err(Error::IncompatibleRange);
        }
        let text = self.content()?;
        let mut offsets = text
            .char_indices()
            .map(|(index, _)| index)
            .chain([text.len()]);
        let begin = offsets
            .nth(start as usize)
            .ok_or(Error::IncompatibleRange)?;
        if start == end {
            return Ok(&text[begin..begin]);
        }
        let finish = offsets
            .nth((end - start - 1) as usize)
            .ok_or(Error::IncompatibleRange)?;
        Ok(&text[begin..finish])
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Endpoint {
    Object(ObjectRef),
    Property(PropertyRef),
}

/// New properties have an explicit owner. Legacy open records retain their representation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedProperty {
    pub property: OpenProperty,
    pub owner: ObjectRef,
    pub provenance: String,
}

impl OwnedProperty {
    pub(crate) fn validate(&self) -> Result<()> {
        check_id(&self.property.representation)?;
        check_id(&self.property.value)?;
        check_id(&self.provenance)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TextUnit {
    Utf8Scalar,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextAnchor {
    pub text: ObjectRef,
    pub unit: TextUnit,
    pub start: u32,
    pub end: u32,
}

impl TextAnchor {
    pub fn select<'a>(&self, text: &'a TextVersion) -> Result<&'a str> {
        if self.text != text.key || self.start >= self.end {
            return Err(Error::IncompatibleRange);
        }
        text.select(self.start, self.end)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MappingPrecision {
    Segment,
    Word,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextMapping {
    pub anchor: TextAnchor,
    pub span: Span,
    pub precision: MappingPrecision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RelationKind {
    Association,
    Source,
    Description,
    Revision,
    Translation,
    Adaptation,
    Summary,
    MeaningClaim,
    Dependency,
    Mapping(TextMapping),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticRelation {
    pub from: Endpoint,
    pub to: Endpoint,
    pub kind: RelationKind,
    pub evidence: String,
}
