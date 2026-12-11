//! Public native media and bounded processing contract.
pub(crate) mod audio_graph;
mod computation;
pub(crate) mod lease;
pub(crate) mod policy;
pub use computation::AudioBuiltin;
pub use lease::MediaReadLease;
pub use policy::MediaPolicy;

use serde::{Deserialize, Serialize};
pub use tom_core::media::{MediaObject, MediaOrigin, MediaStream, Signal, SourceEvidence};
use tom_core::{ObjectRef, Revision};
pub use tom_media::general::{
    Alpha, AudioFormat, AudioInput, AudioOperation, AudioOutput, AudioSignal, Canvas, Clipping,
    Color, DecodeRequest, FfmpegProvider, FiniteSource, FrameRate, LayerTransform, MediaProvider,
    PixelFormat, ProviderInfo, Rect, Rounding, SampleFormat, Sampling, SourceInfo, VisualInput,
    VisualSignal, VisualTiming, WaveLayout,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[serde(with = "decimal")]
    pub temporary_bytes: u64,
    #[serde(with = "decimal")]
    pub working_bytes: u64,
    pub block_frames: u32,
    #[serde(default)]
    pub deadline_ms: Option<u32>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            temporary_bytes: policy::DEFAULT_TEMPORARY_BYTES,
            working_bytes: 16 * 1024 * 1024,
            block_frames: 4096,
            deadline_ms: None,
        }
    }
}

impl Budget {
    pub(crate) fn check(self) -> crate::Result<()> {
        if self.temporary_bytes == 0
            || self.working_bytes == 0
            || self.working_bytes > policy::MAX_WORKING_BYTES
            || !(1..=65_536).contains(&self.block_frames)
            || self
                .deadline_ms
                .is_some_and(|ms| !(1..=3_600_000).contains(&ms))
        {
            return Err(tom_media::Error::Limit.into());
        }
        Ok(())
    }
}

pub(crate) mod decimal {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(n: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(n)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let s = String::deserialize(deserializer)?;
        let value: u64 = s.parse().map_err(serde::de::Error::custom)?;
        if value.to_string() != s {
            return Err(serde::de::Error::custom("noncanonical decimal"));
        }
        Ok(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    pub provider: String,
    pub file: String,
    pub decode: DecodeRequest,
    #[serde(default)]
    pub budget: Budget,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSelection {
    pub object: ObjectRef,
    #[serde(with = "decimal")]
    pub start: u64,
    #[serde(with = "decimal")]
    pub end: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioRequest {
    pub inputs: Vec<AudioSelection>,
    pub operation: AudioOperation,
    pub output: AudioOutput,
    #[serde(default)]
    pub budget: Budget,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualLayer {
    pub object: ObjectRef,
    pub timing: VisualTiming,
    pub transform: LayerTransform,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualComposition {
    pub canvas: Canvas,
    pub layers: Vec<VisualLayer>,
    #[serde(default)]
    pub budget: Budget,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MkvExport {
    pub visual: ObjectRef,
    pub rate: FrameRate,
    pub audio: Option<ObjectRef>,
    pub file: String,
    #[serde(with = "decimal")]
    pub max_bytes: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WavExport {
    pub audio: Vec<ObjectRef>,
    pub layout: WaveLayout,
    pub file: String,
    #[serde(with = "decimal")]
    pub max_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Running,
    Ready,
    Failed,
    Cancelled,
    Committed,
    Retained,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskStatus {
    pub object: ObjectRef,
    pub state: TaskState,
    /// Completed decoded bytes for import or output samples for audio processing.
    #[serde(with = "decimal")]
    pub completed: u64,
    pub code: Option<&'static str>,
    pub detail: Option<String>,
    pub sources: Option<SourceInfo>,
}
#[derive(Clone, Debug, Serialize)]
pub struct MediaCommit {
    pub object: ObjectRef,
    pub revision: Revision,
    pub reused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AudioBackendInfo {
    pub id: String,
    pub version: String,
}

/// Bounded mechanical computation installed by a trusted host.
pub trait AudioBackend: Send + Sync + 'static {
    fn info(&self) -> AudioBackendInfo;
    fn run(&self, job: AudioBackendJob<'_>) -> tom_media::Result<AudioSignal>;
}

pub struct AudioBackendJob<'a> {
    pub inputs: Vec<AudioInput>,
    pub format: AudioFormat,
    pub rounding: Rounding,
    pub clipping: Clipping,
    pub parameters: &'a tom_core::computation::Parameters,
    pub budget: Budget,
    pub cancel: &'a crate::Cancel,
    pub output: &'a mut dyn std::io::Write,
    pub progress: &'a mut dyn FnMut(u64),
}

#[derive(Serialize)]
pub(crate) struct BackendPlan {
    pub authority: (
        tom_core::computation::ComputationRef,
        tom_core::computation::ComputationRef,
    ),
    pub kernel: AudioBackendInfo,
    pub inputs: Vec<AudioSelection>,
    pub format: AudioFormat,
    pub rounding: Rounding,
    pub clipping: Clipping,
    pub parameters: tom_core::computation::Parameters,
    pub budget: Budget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationSupport {
    Identity,
    RightAngles,
    WholeDegrees,
    RationalDegrees,
}

impl RotationSupport {
    pub(crate) fn accepts(self, angle: tom_core::Time) -> bool {
        let (n, d) = angle.parts();
        match self {
            Self::Identity => angle == tom_core::Time::ZERO,
            Self::RightAngles => d == 1 && n % 90 == 0,
            Self::WholeDegrees => d == 1,
            Self::RationalDegrees => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualBackendInfo {
    pub id: String,
    pub version: String,
    pub sampling: Vec<Sampling>,
    pub rotation: RotationSupport,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualBackendKey {
    pub id: String,
    pub version: String,
}

/// Render into the public finite canvas contract using an explicitly installed implementation.
pub trait VisualBackend: Send + Sync + 'static {
    fn info(&self) -> VisualBackendInfo;
    fn run(&self, job: VisualBackendJob<'_>) -> tom_media::Result<VisualSignal>;
}

pub struct VisualBackendJob<'a> {
    pub canvas: Canvas,
    pub inputs: Vec<VisualInput>,
    pub budget: Budget,
    pub cancel: &'a crate::Cancel,
    pub output: &'a mut dyn std::io::Write,
    pub progress: &'a mut dyn FnMut(u64),
}
