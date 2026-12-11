use super::{Budget, decimal};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

pub(super) const DEFAULT_TEMPORARY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(super) const MAX_WORKING_BYTES: u64 = 64 * 1024 * 1024;

/// Trusted launch policy for native finite media. None of these limits is set by editor IPC.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MediaPolicy {
    #[serde(with = "decimal")]
    pub max_task_working_bytes: u64,
    #[serde(with = "decimal")]
    pub max_task_temporary_bytes: u64,
    #[serde(with = "decimal")]
    pub max_session_temporary_bytes: u64,
    /// Logical bytes of distinct stored canonical files. The default is uncapped.
    #[serde(with = "decimal")]
    pub max_project_canonical_bytes: u64,
    /// Separate per-artifact limit for SDK WAVE and Matroska exports.
    #[serde(with = "decimal")]
    pub max_export_bytes: u64,
}

impl Default for MediaPolicy {
    fn default() -> Self {
        Self {
            max_task_working_bytes: MAX_WORKING_BYTES,
            max_task_temporary_bytes: DEFAULT_TEMPORARY_BYTES,
            max_session_temporary_bytes: 4 * DEFAULT_TEMPORARY_BYTES,
            max_project_canonical_bytes: u64::MAX,
            max_export_bytes: DEFAULT_TEMPORARY_BYTES,
        }
    }
}

impl MediaPolicy {
    pub(crate) fn validate(self) -> Result<()> {
        if self.max_task_temporary_bytes == 0
            || self.max_task_temporary_bytes > self.max_session_temporary_bytes
            || !(1..=MAX_WORKING_BYTES).contains(&self.max_task_working_bytes)
        {
            return Err(Error::invalid("invalid native media host policy"));
        }
        Ok(())
    }

    pub(crate) fn check_task(self, budget: Budget) -> Result<()> {
        budget.check()?;
        check_bytes(
            "host task working memory",
            budget.working_bytes,
            self.max_task_working_bytes,
        )?;
        check_bytes(
            "host task temporary disk",
            budget.temporary_bytes,
            self.max_task_temporary_bytes,
        )
    }

    pub(crate) fn check_export(self, requested: u64) -> Result<()> {
        if requested == 0 {
            return Err(tom_media::Error::Limit.into());
        }
        check_bytes("host export output", requested, self.max_export_bytes)
    }
}

pub(crate) fn check_bytes(resource: &'static str, requested: u64, limit: u64) -> Result<()> {
    if requested > limit {
        return Err(Error::ResourceBudget {
            resource,
            requested,
            limit,
        });
    }
    Ok(())
}
