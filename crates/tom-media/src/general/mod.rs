//! Finite provider and exact sample formats for external SDK consumers.
mod audio;
mod compose;
mod mux;
mod wave;
mod wire;
pub use compose::*;
pub use mux::MkvSources;
pub use wave::{WaveLayout, export_wave};
mod ffmpeg;
pub use audio::*;
pub use ffmpeg::FfmpegProvider;

use crate::{Cancel, Member, Result};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};
use tom_core::media::{MediaStream, Signal, SourceEvidence};

pub use tom_core::media::{
    Alpha, AudioFormat, AudioSignal, Color, PixelFormat, SampleFormat, VisualSignal,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub interpretation_version: String,
    pub containers: Vec<String>,
    pub audio: Vec<SampleFormat>,
    pub formats: Vec<PixelFormat>,
    /// The authority supplies verified seekable ranges after the finite copy.
    pub native_seek: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub container: String,
    pub sha256: [u8; 32],
    pub streams: Vec<MediaStream>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecodeRequest {
    pub member: Member,
    /// Applies only when source SDR color metadata is unspecified.
    #[serde(default)]
    pub assume_sdr: bool,
}

/// Providers have a bounded lifetime and do not retain exclusive access to the authority.
/// Work directories are private and owned by TOM. Implementations must honor cancellation and
/// include all provider scratch in the supplied budget.
pub trait MediaProvider: Send + Sync + 'static {
    fn info(&self) -> ProviderInfo;
    fn bind(
        &self,
        source: &Path,
        scratch: &Path,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Box<dyn FiniteSource>>;
}

pub trait FiniteSource: Send {
    fn info(&self) -> &SourceInfo;
    fn scratch_bytes(&self) -> u64;
    /// Consumes one selected stream and writes canonical samples or frames in presentation order.
    /// The SDK limits and hashes the sink and verifies the returned interpretation and length.
    fn decode(
        &self,
        request: DecodeRequest,
        out: &mut dyn Write,
        cancel: &Cancel,
    ) -> Result<(Signal, SourceEvidence)>;
}
