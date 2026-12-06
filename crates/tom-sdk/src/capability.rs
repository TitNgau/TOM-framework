//! Contract and receipt types for finite public capabilities.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tom_core::Span;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PcmComparison {
    Exact,
    AbsoluteSamples { tolerance: u16 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComputationContract {
    pub comparison: PcmComparison,
    pub information_loss: bool,
}

impl ComputationContract {
    pub fn gain() -> Self {
        Self {
            comparison: PcmComparison::Exact,
            information_loss: true,
        }
    }

    /// Compare concrete samples, in signed 16-bit PCM units.
    pub fn verify(&self, output: &[i16], reference: &[i16]) -> Result<()> {
        let limit = match self.comparison {
            PcmComparison::Exact => 0,
            PcmComparison::AbsoluteSamples { tolerance } => tolerance,
        };
        if output.len() != reference.len()
            || output
                .iter()
                .zip(reference)
                .any(|(&a, &b)| a.abs_diff(b) > limit)
        {
            return Err(Error::ContractMismatch);
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IntelligenceResult {
    pub model: String,
    pub text: String,
    pub segments: Vec<Segment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Segment {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl IntelligenceResult {
    pub fn validate(&self, count: usize) -> Result<()> {
        if self.model.trim().is_empty()
            || self.segments.is_empty() != self.text.is_empty()
            || self
                .segments
                .iter()
                .any(|s| s.start >= s.end || s.end > count || s.text.trim().is_empty())
            || self.segments.windows(2).any(|v| v[0].end > v[1].start)
        {
            return Err(Error::invalid("intelligence response or segment coverage"));
        }
        Ok(())
    }
}

pub(crate) const COVERAGE: &str = "tom.analysis.coverage.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnalysisManifest {
    pub rate: u32,
    pub precision: String,
    pub context: String,
    pub model: String,
    pub resources: Vec<ResourceVersion>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceVersion {
    pub name: String,
    pub sha256: String,
}

impl AnalysisManifest {
    pub fn valid(&self) -> bool {
        let mut names = std::collections::BTreeSet::new();
        (8000..=192000).contains(&self.rate)
            && matches!(self.precision.as_str(), "Segment" | "Word")
            && crate::exchange::token(&self.context)
            && !self.model.trim().is_empty()
            && !self.resources.is_empty()
            && self.resources.len() <= 16
            && self.resources.iter().all(|r| {
                crate::exchange::token(&r.name) && names.insert(&r.name) && valid_digest(&r.sha256)
            })
    }
}

fn valid_digest(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Coverage {
    pub media: Value,
    pub range: Value,
    pub context: String,
    pub precision: String,
    pub model: String,
    pub input_sha256: String,
}

impl Coverage {
    pub fn assess(
        &self,
        media: &Value,
        requested: Span,
        context: &str,
        precision: &str,
    ) -> Result<Value> {
        let owned = crate::exchange::range(&self.range)?;
        if !valid_digest(&self.input_sha256) || self.model.trim().is_empty() {
            return Err(Error::invalid("analysis provenance"));
        }
        let rank = |value: &str| match value {
            "Segment" => Ok(0),
            "Word" => Ok(1),
            _ => Err(Error::invalid("analysis precision")),
        };
        let available = rank(&self.precision)?;
        let needed = rank(precision)?;
        let mut overlap = None;
        let status = if &self.media != media {
            "identity_mismatch"
        } else if self.context != context {
            "context_mismatch"
        } else if available < needed {
            "precision_insufficient"
        } else if let Some(common) = owned.intersection(requested) {
            overlap = Some(crate::exchange::range_json(common));
            if common == requested {
                "compatible"
            } else {
                "partial"
            }
        } else {
            "no_coverage"
        };
        Ok(
            json!({"status":status,"covered":overlap,"available":self.range,
            "model":self.model,"precision":self.precision,"context":self.context}),
        )
    }
}
