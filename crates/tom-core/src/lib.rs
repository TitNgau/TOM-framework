//! TOM F1 public semantics, authoritative Model, Editing and Query.
//! This crate has no media, persistence or application adapters.

#![forbid(unsafe_code)]

mod editing;
mod expression;
mod history;
mod model;
mod query;
mod time;
mod types;
mod versions;

pub use editing::Edit;
pub use expression::{
    Endpoint, MappingPrecision, OwnedProperty, PromptOrigin, PromptVersion, RelationKind,
    SemanticRelation, TextAnchor, TextMapping, TextUnit,
};
pub use model::{Checkpoint, CompactCheckpoint, Model, RestoreTimings, Revision};
pub use query::{Projection, Query};
pub use time::{Span, Time};
pub use types::{
    AudioVersion, Description, DescriptionScope, ObjectRef, OpenProperty, OperationRef, Pcm,
    Precision, PromptRef, PropertyRef, PropertyVersion, Use, VisualVersion,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    ZeroDenominator,
    Overflow,
    InvalidRange,
    InvalidId,
    InvalidFormat,
    MissingReference,
    DuplicateRelation,
    ImmutableVersion,
    IncompatibleRange,
    Conflict,
    NoChange,
    NoHistory,
    InvalidCheckpoint,
    IdentityUnavailable,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = match self {
            Self::ZeroDenominator => "zero time denominator",
            Self::Overflow => "value exceeds representable bounds",
            Self::InvalidRange => "reversed half-open range",
            Self::InvalidId => "empty identity or zero version",
            Self::InvalidFormat => "invalid F1 media or information format",
            Self::MissingReference => "reference is absent from the current state",
            Self::DuplicateRelation => "relation identity is already in use",
            Self::ImmutableVersion => "version is already registered or its content is reserved",
            Self::IncompatibleRange => "range is incompatible with the media or mapping",
            Self::Conflict => "expected revision is stale or belongs to another authority",
            Self::NoChange => "editing request produces no state change",
            Self::NoHistory => "requested history direction is empty",
            Self::InvalidCheckpoint => "checkpoint violates Model invariants",
            Self::IdentityUnavailable => "system could not allocate an authority identity",
        };
        f.write_str(detail)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
