use crate::types::check_id;
use crate::{Error, ObjectRef, OpenProperty, PromptRef, PropertyRef, Result, Span};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptVersion {
    pub key: PromptRef,
    pub text: String,
    pub origin: PromptOrigin,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PromptOrigin {
    Human { author: String },
    External { capability: String, receipt: String },
    Legacy { property: PropertyRef },
}

impl PromptVersion {
    pub(crate) fn validate(&self) -> Result<()> {
        check_id(&self.text)?;
        match &self.origin {
            PromptOrigin::Human { author } => check_id(author),
            PromptOrigin::External {
                capability,
                receipt,
            } => {
                check_id(capability)?;
                check_id(receipt)
            }
            PromptOrigin::Legacy { .. } => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Endpoint {
    Prompt(PromptRef),
    Object(ObjectRef),
    Property(PropertyRef),
}

/// New properties have an explicit owner. Legacy open records retain their representation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedProperty {
    pub property: OpenProperty,
    pub owner: Endpoint,
}

impl OwnedProperty {
    pub(crate) fn validate(&self) -> Result<()> {
        check_id(&self.property.representation)?;
        check_id(&self.property.value)?;
        if matches!(self.owner, Endpoint::Property(_)) {
            return Err(Error::InvalidFormat);
        }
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
    pub prompt: PromptRef,
    pub unit: TextUnit,
    pub start: u32,
    pub end: u32,
}

impl TextAnchor {
    pub fn select<'a>(&self, prompt: &'a PromptVersion) -> Result<&'a str> {
        if self.prompt != prompt.key || self.start >= self.end {
            return Err(Error::IncompatibleRange);
        }
        let mut indices = prompt.text.char_indices();
        let start = indices
            .nth(self.start as usize)
            .ok_or(Error::IncompatibleRange)?
            .0;
        let tail = &prompt.text[start..];
        let len = (self.end - self.start) as usize;
        let end = tail
            .char_indices()
            .map(|(index, _)| index)
            .chain([tail.len()])
            .nth(len)
            .ok_or(Error::IncompatibleRange)?;
        Ok(&tail[..end])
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
