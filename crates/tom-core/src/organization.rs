use crate::{Error, ObjectRef, ObjectVersion, Result, Span, Time, types::check_id};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ContentRange {
    VisualTime(Span),
    AudioSamples {
        start: u64,
        end: u64,
    },
    VisualPixels {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    VisualFrames {
        start: u64,
        end: u64,
    },
    TextScalars {
        start: u32,
        end: u32,
    },
}

impl ContentRange {
    pub fn validate(&self, object: &ObjectVersion) -> Result<()> {
        match (self, object) {
            (Self::VisualTime(span), _)
                if !span.is_empty()
                    && span.start() >= Time::ZERO
                    && object
                        .visual_shape()
                        .and_then(|(_, _, grid)| grid.last())
                        .is_some_and(|end| span.end() <= *end) =>
            {
                Ok(())
            }
            (Self::AudioSamples { start, end }, _)
                if start < end
                    && object
                        .audio_shape()
                        .is_some_and(|(_, frames)| *end <= frames) =>
            {
                Ok(())
            }
            (
                Self::VisualPixels {
                    x,
                    y,
                    width,
                    height,
                },
                _,
            ) if *width > 0
                && *height > 0
                && object.visual_shape().is_some_and(|(w, h, _)| {
                    x.checked_add(*width).is_some_and(|end| end <= w)
                        && y.checked_add(*height).is_some_and(|end| end <= h)
                }) =>
            {
                Ok(())
            }
            (Self::VisualFrames { start, end }, _)
                if start < end
                    && object.visual_shape().is_some_and(|(_, _, grid)| {
                        *end <= grid.len().saturating_sub(1) as u64
                    }) =>
            {
                Ok(())
            }
            (Self::TextScalars { start, end }, ObjectVersion::Text(text)) => {
                if start <= end && *end <= text.scalar_count() {
                    Ok(())
                } else {
                    Err(Error::IncompatibleRange)
                }
            }
            _ => Err(Error::IncompatibleRange),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Domain {
    Timeline,
    Document,
    Plane { unit: String },
}

impl Domain {
    pub(crate) fn validate(&self) -> Result<()> {
        if let Self::Plane { unit } = self {
            check_id(unit)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Position {
    Time(Span),
    Order(u64),
    Rect {
        x: i64,
        y: i64,
        width: u32,
        height: u32,
    },
}

impl Position {
    pub(crate) fn validate(&self, domain: &Domain) -> Result<()> {
        match (self, domain) {
            (Self::Time(span), Domain::Timeline) if !span.is_empty() => span.length().map(|_| ()),
            (Self::Order(_), Domain::Document) => Ok(()),
            (
                Self::Rect {
                    x,
                    y,
                    width,
                    height,
                },
                Domain::Plane { .. },
            ) if *width > 0
                && *height > 0
                && x.checked_add(i64::from(*width)).is_some()
                && y.checked_add(i64::from(*height)).is_some() =>
            {
                Ok(())
            }
            _ => Err(Error::IncompatibleRange),
        }
    }

    pub(crate) fn conflicts(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Time(a), Self::Time(b)) => a.intersection(*b).is_some(),
            (Self::Order(a), Self::Order(b)) => a == b,
            (
                Self::Rect {
                    x,
                    y,
                    width,
                    height,
                },
                Self::Rect {
                    x: a,
                    y: b,
                    width: w,
                    height: h,
                },
            ) => {
                *x < *a + i64::from(*w)
                    && *a < *x + i64::from(*width)
                    && *y < *b + i64::from(*h)
                    && *b < *y + i64::from(*height)
            }
            _ => false,
        }
    }

    pub(crate) fn order(&self) -> PositionOrder {
        match self {
            Self::Time(span) => PositionOrder::Timeline(span.start()),
            Self::Order(rank) => PositionOrder::Document(*rank),
            Self::Rect { x, y, .. } => PositionOrder::Plane(*x, *y),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) enum PositionOrder {
    Timeline(Time),
    Document(u64),
    Plane(i64, i64),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementSpec {
    pub domain: String,
    pub object: ObjectRef,
    pub source: Option<ContentRange>,
    pub position: Position,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub generation: u64,
    pub spec: PlacementSpec,
    #[serde(default, skip_serializing_if = "PlacementSettings::is_empty")]
    pub settings: PlacementSettings,
}

/// Local configuration belongs to a placement and does not mutate its referenced Object.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementSettings {
    pub computation: Option<crate::computation::ComputationRef>,
    pub parameters: crate::computation::Parameters,
}
impl PlacementSettings {
    pub(crate) fn is_empty(&self) -> bool {
        self.computation.is_none() && self.parameters.is_empty()
    }
}

/// The ordered member list is the authority for composite membership.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberSpec {
    pub object: ObjectRef,
    pub role: String,
    pub source: Option<ContentRange>,
    pub position: Position,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeSpec {
    pub key: ObjectRef,
    pub domain: Domain,
    pub members: Vec<MemberSpec>,
}
