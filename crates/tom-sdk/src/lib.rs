//! Public finite-media SDK. Logical operations and the local transport share a single authority.
#![forbid(unsafe_code)]

mod capability;
pub mod computation;
#[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
mod device_service;
pub use tom_exchange as exchange;
mod protocol;

#[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
pub use tom_coreaudio::CoreAudio;
/// Native SDK control and data entry for continuous media.
pub use tom_media::{Cancel, Member, continuous, device};

/// Reference device qualifications tied to the conditions of the F6 evidence.
pub fn reference_device_qualifications() -> Result<device::QualificationCatalog> {
    Ok(serde_json::from_str(include_str!(
        "../qualifications/f6.json"
    ))?)
}
mod extension;
pub mod general;
#[cfg(unix)]
pub mod production;
#[cfg(unix)]
pub mod production_preview;
#[cfg(unix)]
pub mod production_program;
#[cfg(unix)]
mod production_receipt;
mod session;
#[cfg(unix)]
pub mod transport;
mod visual;
pub use capability::{ComputationContract, PcmComparison};
pub use session::{Access, BindingProof, MediaFrame, Session};

use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Denied,
    Conflict,
    Timeout,
    ContractMismatch,
    ResourceBudget {
        resource: &'static str,
        requested: u64,
        limit: u64,
    },
    Io(io::Error),
    Json(serde_json::Error),
    Core(tom_core::Error),
    Local(tom_local::Error),
    Media(tom_media::Error),
    Exchange(tom_exchange::Error),
}
impl Error {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Media(tom_media::Error::PublicationUncertain(_)) => "commit_uncertain",
            Self::Timeout | Self::Media(tom_media::Error::Timeout) => "timeout",
            Self::ContractMismatch => "contract_mismatch",
            Self::Media(tom_media::Error::Cancelled) => "cancelled",
            Self::Core(tom_core::Error::HistoryConflict)
            | Self::Local(tom_local::Error::Core(tom_core::Error::HistoryConflict)) => {
                "history_conflict"
            }
            Self::Core(tom_core::Error::NoHistory)
            | Self::Local(tom_local::Error::Core(tom_core::Error::NoHistory)) => "no_history",
            Self::Conflict
            | Self::Core(tom_core::Error::Conflict)
            | Self::Local(tom_local::Error::Core(tom_core::Error::Conflict)) => "conflict",
            Self::Media(tom_media::Error::Replaced)
            | Self::Core(
                tom_core::Error::ImmutableVersion
                | tom_core::Error::ObjectKindMismatch
                | tom_core::Error::VersionSequence,
            )
            | Self::Local(tom_local::Error::Core(
                tom_core::Error::ImmutableVersion
                | tom_core::Error::ObjectKindMismatch
                | tom_core::Error::VersionSequence,
            ))
            | Self::Local(
                tom_local::Error::ResourceMismatch | tom_local::Error::OriginalSourceChanged,
            ) => "identity",
            Self::ResourceBudget { .. }
            | Self::Core(tom_core::Error::ResourceLimit)
            | Self::Media(tom_media::Error::Limit)
            | Self::Local(tom_local::Error::ResourceLimit) => "limit",
            Self::Core(tom_core::Error::ForeignIssuer)
            | Self::Local(tom_local::Error::Core(tom_core::Error::ForeignIssuer)) => "denied",
            Self::Core(tom_core::Error::IncompatibleRange | tom_core::Error::InvalidRange)
            | Self::Local(tom_local::Error::Core(
                tom_core::Error::IncompatibleRange | tom_core::Error::InvalidRange,
            )) => "range",
            Self::Local(
                tom_local::Error::UnsupportedFormat
                | tom_local::Error::UnsupportedSchema(_)
                | tom_local::Error::UnsupportedMinor(_),
            ) => "format",
            Self::Exchange(tom_exchange::Error::Limit(_)) => "limit",
            Self::Invalid(_) | Self::Json(_) | Self::Exchange(_) => "invalid",
            _ => "failed",
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "invalid request: {s}"),
            Self::Denied => f.write_str("permission denied"),
            Self::Conflict => f.write_str("stale revision or conflicting public identity"),
            Self::Timeout => f.write_str("capability deadline exceeded"),
            Self::ContractMismatch => {
                f.write_str("actual result violates its declared comparison contract")
            }
            Self::ResourceBudget {
                resource,
                requested,
                limit,
            } => {
                write!(
                    f,
                    "{resource} requires {requested} bytes, limit is {limit} bytes"
                )
            }
            Self::Io(e) => e.fmt(f),
            Self::Json(e) => e.fmt(f),
            Self::Core(e) => e.fmt(f),
            Self::Local(e) => e.fmt(f),
            Self::Media(e) => e.fmt(f),
            Self::Exchange(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for Error {}
macro_rules! convert {
    ($variant:ident,$error:path) => {
        impl From<$error> for Error {
            fn from(error: $error) -> Self {
                Self::$variant(error)
            }
        }
    };
}
convert!(Io, io::Error);
convert!(Json, serde_json::Error);
convert!(Core, tom_core::Error);
convert!(Local, tom_local::Error);
convert!(Media, tom_media::Error);
convert!(Exchange, tom_exchange::Error);
pub type Result<T> = std::result::Result<T, Error>;
