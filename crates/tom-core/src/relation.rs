//! R3 facts. Coordinate claims and operation intent have independent lifetimes.
use crate::{ContentRange, Error, ObjectRef, Result, Span, Time, types::check_id};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub actor: String,
    pub method: String,
    pub detail: String,
}

impl Evidence {
    pub(crate) fn validate(&self) -> Result<()> {
        check_id(&self.actor)?;
        check_id(&self.method)?;
        check_id(&self.detail)?;
        if self.actor.len() + self.method.len() + self.detail.len() > 4096 {
            return Err(Error::ResourceLimit);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub object: ObjectRef,
    pub role: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PrecisionKind {
    Segment,
    Word,
    Grapheme,
    Orthographic,
    Token,
    Exact,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub object: ObjectRef,
    pub range: ContentRange,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MapLaw {
    /// An evidenced correspondence between complete ranges.
    Whole,
    /// Ordered boundary pairs expressed in the integer units of the two endpoints.
    Boundaries(Vec<[u64; 2]>),
    /// Exact affine transform between integer grids; off-grid queries fail.
    Affine,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentMap {
    pub source: Region,
    pub target: Region,
    pub precision: PrecisionKind,
    pub law: MapLaw,
    pub evidence: Evidence,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementPin {
    pub id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Fact {
    Provenance {
        inputs: Vec<Role>,
        outputs: Vec<Role>,
        evidence: Evidence,
    },
    Association {
        ends: Vec<Role>,
        predicate: String,
        evidence: Evidence,
    },
    ContentMap(ContentMap),
    Sync {
        left: PlacementPin,
        right: PlacementPin,
        map: Option<String>,
        evidence: Evidence,
    },
    OperationBinding {
        operation: String,
        sync: String,
        evidence: Evidence,
    },
    Annotation {
        owner: AnnotationOwner,
        schema: String,
        value: String,
        evidence: Evidence,
    },
    ComputationAssociation {
        ends: Vec<crate::computation::ComputationRef>,
        predicate: String,
        evidence: Evidence,
    },
    ResultOrigin {
        result: ObjectRef,
        definition: crate::computation::ComputationRef,
        configuration: crate::computation::ComputationRef,
        usage: Option<crate::computation::ComputationRef>,
        output: String,
        run: String,
        receipt: String,
        inputs: Vec<ObjectRef>,
        evidence: Evidence,
    },
    /// An uninterpreted extension preserved with its original document namespace.
    Opaque {
        document: String,
        record: String,
        evidence: Evidence,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AnnotationOwner {
    Object(ObjectRef),
    Computation(crate::computation::ComputationRef),
    Fact(String),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Axis {
    Samples(u64),
    Frames(u64),
    Scalars(u64),
    Time(Time),
    Pixels,
}

impl ContentRange {
    pub(crate) fn bounds(&self) -> (Axis, Axis) {
        match *self {
            Self::AudioSamples { start, end } => (Axis::Samples(start), Axis::Samples(end)),
            Self::VisualFrames { start, end } => (Axis::Frames(start), Axis::Frames(end)),
            Self::TextScalars { start, end } => {
                (Axis::Scalars(start.into()), Axis::Scalars(end.into()))
            }
            Self::VisualTime(span) => (Axis::Time(span.start()), Axis::Time(span.end())),
            Self::VisualPixels { .. } => (Axis::Pixels, Axis::Pixels),
        }
    }

    pub fn ordinals(&self) -> Option<(u64, u64)> {
        match *self {
            Self::AudioSamples { start, end } | Self::VisualFrames { start, end } => {
                Some((start, end))
            }
            Self::TextScalars { start, end } => Some((start.into(), end.into())),
            _ => None,
        }
    }

    fn on_same_axis(&self, a: u64, b: u64) -> Result<Self> {
        match self {
            Self::AudioSamples { .. } => Ok(Self::AudioSamples { start: a, end: b }),
            Self::VisualFrames { .. } => Ok(Self::VisualFrames { start: a, end: b }),
            Self::TextScalars { .. } => Ok(Self::TextScalars {
                start: a.try_into().map_err(|_| Error::Overflow)?,
                end: b.try_into().map_err(|_| Error::Overflow)?,
            }),
            _ => Err(Error::IncompatibleRange),
        }
    }

    pub fn intersection(&self, other: &Self) -> Option<Self> {
        if !self.overlaps(other) {
            return None;
        }
        match (self, other) {
            (Self::VisualTime(a), Self::VisualTime(b)) => a.intersection(*b).map(Self::VisualTime),
            (
                Self::VisualPixels {
                    x,
                    y,
                    width,
                    height,
                },
                Self::VisualPixels {
                    x: a,
                    y: b,
                    width: w,
                    height: h,
                },
            ) => {
                let left = (*x).max(*a);
                let top = (*y).max(*b);
                let right = x.checked_add(*width)?.min(a.checked_add(*w)?);
                let bottom = y.checked_add(*height)?.min(b.checked_add(*h)?);
                Some(Self::VisualPixels {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                })
            }
            _ => {
                let (a, b) = self.ordinals()?;
                let (c, d) = other.ordinals()?;
                self.on_same_axis(a.max(c), b.min(d)).ok()
            }
        }
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::VisualPixels {
                    x,
                    y,
                    width,
                    height,
                },
                Self::VisualPixels {
                    x: a,
                    y: b,
                    width: w,
                    height: h,
                },
            ) => {
                let (x, y, a, b) = (u64::from(*x), u64::from(*y), u64::from(*a), u64::from(*b));
                x < a + u64::from(*w)
                    && a < x + u64::from(*width)
                    && y < b + u64::from(*h)
                    && b < y + u64::from(*height)
            }
            _ => {
                let (a, b) = self.bounds();
                let (c, d) = other.bounds();
                std::mem::discriminant(&a) == std::mem::discriminant(&c) && a < d && c < b
            }
        }
    }

    pub fn visual_time(start: Time, end: Time) -> Result<Self> {
        Ok(Self::VisualTime(Span::new(start, end)?))
    }
}

impl ContentMap {
    pub fn validate_structure(&self) -> Result<()> {
        let (a, b) = self.source.range.bounds();
        let (c, d) = self.target.range.bounds();
        if (a >= b && a != Axis::Pixels) || (c >= d && c != Axis::Pixels) {
            return Err(Error::IncompatibleRange);
        }
        self.evidence.validate()?;
        if self.evidence.method == "asr-segment"
            && (self.precision != PrecisionKind::Segment || self.law != MapLaw::Whole)
        {
            return Err(Error::InsufficientPrecision);
        }
        match &self.law {
            MapLaw::Whole => Ok(()),
            MapLaw::Affine => {
                if self.precision != PrecisionKind::Exact
                    || self.source.range.ordinals().is_none()
                    || self.target.range.ordinals().is_none()
                {
                    return Err(Error::IncompatibleRange);
                }
                Ok(())
            }
            MapLaw::Boundaries(pairs) => {
                let (a, b) = self
                    .source
                    .range
                    .ordinals()
                    .ok_or(Error::IncompatibleRange)?;
                let (c, d) = self
                    .target
                    .range
                    .ordinals()
                    .ok_or(Error::IncompatibleRange)?;
                if pairs.len() > 4096 {
                    return Err(Error::ResourceLimit);
                }
                if pairs.first() != Some(&[a, c])
                    || pairs.last() != Some(&[b, d])
                    || pairs
                        .windows(2)
                        .any(|p| p[0][0] >= p[1][0] || p[0][1] >= p[1][1])
                {
                    return Err(Error::IncompatibleRange);
                }
                Ok(())
            }
        }
    }

    pub fn project(&self, selected: &ContentRange, reverse: bool) -> Result<ContentRange> {
        let (from, to) = if reverse {
            (&self.target.range, &self.source.range)
        } else {
            (&self.source.range, &self.target.range)
        };
        if selected == from {
            return Ok(to.clone());
        }
        if std::mem::discriminant(selected) != std::mem::discriminant(from) {
            return Err(Error::IncompatibleRange);
        }
        let (a, b) = selected.ordinals().ok_or(Error::InsufficientPrecision)?;
        let (min, max) = from.ordinals().ok_or(Error::InsufficientPrecision)?;
        if a < min || b > max || a >= b {
            return Err(Error::IncompatibleRange);
        }
        match &self.law {
            MapLaw::Whole => Err(Error::InsufficientPrecision),
            MapLaw::Boundaries(pairs) => {
                let (i, j) = if reverse { (1, 0) } else { (0, 1) };
                let boundary = |point| {
                    pairs
                        .binary_search_by_key(&point, |p| p[i])
                        .map(|k| pairs[k][j])
                        .map_err(|_| Error::InsufficientPrecision)
                };
                to.on_same_axis(boundary(a)?, boundary(b)?)
            }
            MapLaw::Affine => {
                let (lo, hi) = to.ordinals().ok_or(Error::InsufficientPrecision)?;
                let endpoint = |v: u64| {
                    let numerator = u128::from(v - min) * u128::from(hi - lo);
                    let divisor = u128::from(max - min);
                    if numerator % divisor != 0 {
                        return Err(Error::InsufficientPrecision);
                    }
                    Ok(lo + (numerator / divisor) as u64)
                };
                to.on_same_axis(endpoint(a)?, endpoint(b)?)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelationCursor {
    pub revision: crate::Revision,
    pub object: ObjectRef,
    pub range: Option<ContentRange>,
    pub id: String,
    pub reverse: bool,
}

#[derive(Debug, Serialize)]
pub struct MappingPage<'a> {
    pub revision: crate::Revision,
    pub entries: Vec<(&'a str, bool, &'a ContentMap)>,
    pub next: Option<RelationCursor>,
}
