//! TOM F1 public semantics, authoritative Model, Editing and Query.
//! This crate has no media, persistence or application adapters.

#![forbid(unsafe_code)]

pub mod computation;
mod editing;
mod expression;
mod history;
pub mod media;
mod model;
mod object;
mod organization;
pub mod original;
mod query;
mod relation;
mod scoped;
pub use scoped::ActionLabel;
mod time;
mod types;
mod versions;

pub use editing::Edit;
pub use expression::{
    Endpoint, MAX_TEXT_BYTES, MappingPrecision, OwnedProperty, RelationKind, SemanticRelation,
    TextAnchor, TextEncoding, TextMapping, TextOrigin, TextUnit, TextVersion,
};
pub use model::{Checkpoint, Model, RestoreTimings, Revision};
pub use object::{IssuerId, ObjectId, ObjectKind, ObjectRef, ObjectVersion};
pub use organization::{
    CompositeSpec, ContentRange, Domain, MemberSpec, Placement, PlacementSettings, PlacementSpec,
    Position,
};
pub use query::{PlacementCursor, PlacementPage, Projection, Query};
pub use relation::{
    AnnotationOwner, ContentMap, Evidence, Fact, MapLaw, MappingPage, PlacementPin, PrecisionKind,
    Region, RelationCursor, Role,
};
pub use time::{Span, Time};
pub use types::{
    AudioVersion, Description, DescriptionScope, OpenProperty, OperationRef, Pcm, Precision,
    PropertyRef, PropertyVersion, Use, VisualVersion,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Computation(&'static str),
    ZeroDenominator,
    Overflow,
    InvalidRange,
    InvalidId,
    InvalidFormat,
    MissingReference,
    DuplicateRelation,
    ImmutableVersion,
    IncompatibleRange,
    InsufficientPrecision,
    StaleBinding,
    Cancelled,
    Conflict,
    NoChange,
    NoHistory,
    HistoryConflict,
    InvalidCheckpoint,
    ForeignIssuer,
    IssuerBusy,
    ObjectKindMismatch,
    VersionSequence,
    ResourceLimit,
    IdentityUnavailable,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = match self {
            Self::Computation(reason) => reason,
            Self::ZeroDenominator => "zero time denominator",
            Self::Overflow => "value exceeds representable bounds",
            Self::InvalidRange => "reversed half-open range",
            Self::InvalidId => "empty identity or zero version",
            Self::InvalidFormat => "invalid media or information format",
            Self::MissingReference => "reference is absent from the current state",
            Self::DuplicateRelation => "relation identity is already in use",
            Self::ImmutableVersion => "version is already registered or its content is reserved",
            Self::InsufficientPrecision => "selection lacks evidenced mapping boundaries",
            Self::Cancelled => "operation cancelled",
            Self::StaleBinding => "placement synchronization is stale",
            Self::IncompatibleRange => "range is incompatible with the media or mapping",
            Self::Conflict => "expected revision is stale or belongs to another authority",
            Self::NoChange => "editing request produces no state change",
            Self::NoHistory => "requested history direction is empty",
            Self::HistoryConflict => {
                "scope history or a later dependency prevents automatic restoration"
            }
            Self::IssuerBusy => "issuer already has a writer in this process",
            Self::ForeignIssuer => "object belongs to another issuer",
            Self::ObjectKindMismatch => "object kind is fixed across versions",
            Self::VersionSequence => "version is not the next unreserved version",
            Self::ResourceLimit => "resource budget exceeded",
            Self::InvalidCheckpoint => "checkpoint violates Model invariants",
            Self::IdentityUnavailable => "system could not allocate an authority identity",
        };
        f.write_str(detail)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
