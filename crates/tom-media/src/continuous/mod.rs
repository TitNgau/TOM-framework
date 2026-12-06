//! Bounded continuous media, independent of authority state and device clocks.
mod endpoints;
mod runtime;
pub mod vst3;

pub use endpoints::{
    AlignedAudio, AudioReceipt, BoundWave, Delay, FloatWav, GapPolicy, ReplayWindow,
    RequiredBranches, WaveReceipt, WaveSource,
};
pub use runtime::{
    Control, MediaLayout, Monitor, Run, launch, launch_with_block_budget, media_layout,
};
use serde::{Deserialize, Serialize};
use std::{fmt, io, sync::Arc, time::Duration};
use tom_core::{Span, Time};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Fault {
    Invalid(String),
    Limit,
    Cancelled,
    Timeout,
    Overload,
    Worker(String),
    Io(String),
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Io(message) | Self::Worker(message) => {
                write!(f, "{self:?}: {message}")
            }
            _ => write!(f, "{self:?}"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
impl From<tom_core::Error> for Fault {
    fn from(error: tom_core::Error) -> Self {
        Self::Invalid(error.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Fault>;
fn invalid(message: impl Into<String>) -> Fault {
    Fault::Invalid(message.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Format {
    Audio { rate: u32, channels: u16 },
    Visual { width: u32, height: u32 },
}
impl Format {
    pub fn block_bytes(self, max_units: usize) -> Result<usize> {
        match self {
            Self::Audio { rate, channels } if rate > 0 && channels > 0 && max_units > 0 => {
                max_units
                    .checked_mul(usize::from(channels) * 4)
                    .ok_or(Fault::Limit)
            }
            Self::Visual { width, height } if width > 0 && height > 0 && max_units == 1 => (width
                as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or(Fault::Limit),
            _ => Err(invalid("format or block limit")),
        }
    }

    fn time(self, origin: Time, index: u64) -> Result<Time> {
        let Self::Audio { rate, .. } = self else {
            return Err(invalid("audio coordinate required"));
        };
        Ok(origin.checked_add(Time::new(
            i64::try_from(index).map_err(|_| Fault::Limit)?,
            i64::from(rate),
        )?)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunId {
    pub session: u64,
    pub generation: u64,
}

impl RunId {
    pub fn fresh() -> Result<Self> {
        let mut random = [0; 8];
        getrandom::fill(&mut random).map_err(|e| Fault::Io(e.to_string()))?;
        Ok(Self {
            session: u64::from_le_bytes(random),
            generation: 1,
        })
    }
    pub fn next_generation(self) -> Result<Self> {
        Ok(Self {
            generation: self.generation.checked_add(1).ok_or(Fault::Limit)?,
            ..self
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Block {
    pub run: RunId,
    pub sequence: u64,
    pub start: u64,
    pub units: usize,
    pub interval: Span,
    pub tail: bool,
}
impl Block {
    pub fn require_run(self, expected: RunId) -> Result<()> {
        if self.run == expected {
            Ok(())
        } else {
            Err(invalid("stale run generation"))
        }
    }
}

/// Payload is borrowed exclusively while producing and computing, and immutably while consuming.
pub enum Payload {
    Audio(Vec<f32>),
    Visual(Vec<u8>),
}
impl Payload {
    fn allocate(format: Format, count: usize) -> Result<Self> {
        fn zeroed<T: Clone>(len: usize, zero: T) -> Result<Vec<T>> {
            let mut data = Vec::new();
            data.try_reserve_exact(len).map_err(|_| Fault::Limit)?;
            data.resize(len, zero);
            Ok(data)
        }
        Ok(match format {
            Format::Audio { .. } => Self::Audio(zeroed(count / 4, 0.0)?),
            Format::Visual { .. } => Self::Visual(zeroed(count, 0)?),
        })
    }
    pub fn audio(&mut self) -> Result<&mut [f32]> {
        match self {
            Self::Audio(v) => Ok(v),
            _ => Err(invalid("expected PCM")),
        }
    }
    pub fn visual(&mut self) -> Result<&mut [u8]> {
        match self {
            Self::Visual(v) => Ok(v),
            _ => Err(invalid("expected RGBA")),
        }
    }
    pub fn audio_samples(&self, count: usize) -> Result<&[f32]> {
        match self {
            Self::Audio(v) => v.get(..count).ok_or(Fault::Limit),
            _ => Err(invalid("expected PCM")),
        }
    }
    pub fn rgba(&self) -> Result<&[u8]> {
        match self {
            Self::Visual(v) => Ok(v),
            _ => Err(invalid("expected RGBA")),
        }
    }
    fn validate(&self, format: Format, units: usize, capacity: usize) -> Result<()> {
        let valid = format.block_bytes(units)?;
        if valid > capacity {
            return Err(Fault::Limit);
        }
        let matches = match (self, format) {
            (Self::Audio(v), Format::Audio { .. }) => {
                v.len().checked_mul(4) == Some(capacity)
                    && v[..valid / 4].iter().all(|sample| sample.is_finite())
            }
            (Self::Visual(v), Format::Visual { .. }) => v.len() == capacity,
            _ => false,
        };
        if matches {
            Ok(())
        } else {
            Err(invalid("payload length, format or sample"))
        }
    }
}

#[derive(Clone, Copy)]
pub struct Input {
    pub units: usize,
    pub interval: Option<Span>,
}

pub trait Source: Send {
    fn format(&self) -> Format;
    fn read(&mut self, block: &mut Payload, control: &Control) -> Result<Option<Input>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Tail {
    Zero,
    Finite(u64),
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum History {
    Stateless,
    OriginReplay,
    ConfigurationOnly,
}
#[derive(Clone, Debug, Serialize)]
pub struct Capability {
    pub id: String,
    pub version: String,
    pub history: History,
    pub tail: Tail,
    pub delay_samples: u32,
}
/// Discover built-in continuous computation roles without loading optional native code.
pub fn discover() -> Vec<Capability> {
    vec![
        Delay::new(1, 0.0).unwrap().capability(),
        Capability {
            id: "tom.continuous.vst3".into(),
            version: "1".into(),
            history: History::ConfigurationOnly,
            tail: Tail::Unknown,
            delay_samples: 0,
        },
    ]
}

pub trait Computation: Send {
    fn capability(&self) -> Capability;
    fn negotiate(&self, format: Format, max_units: usize) -> Result<()> {
        format.block_bytes(max_units).map(|_| ())
    }
    fn activate(&mut self, format: Format, max_units: usize, control: &Control) -> Result<()>;
    fn process(&mut self, block: &Block, payload: &mut Payload, control: &Control) -> Result<()>;
    fn parameter(&mut self, _id: u32, _value: f64, _control: &Control) -> Result<()> {
        Err(invalid("parameter unsupported"))
    }
    fn deactivate(&mut self, _control: &Control) -> Result<()> {
        Ok(())
    }
}

pub trait Sink: Send {
    fn validate_history(&self, _upstream: &[Capability]) -> Result<()> {
        Ok(())
    }
    fn write(&mut self, block: &Block, payload: &Payload, control: &Control) -> Result<()>;
    fn finish(&mut self) -> Result<()> {
        Ok(())
    }
}
impl<T: Sink + ?Sized> Sink for Box<T> {
    fn validate_history(&self, upstream: &[Capability]) -> Result<()> {
        (**self).validate_history(upstream)
    }
    fn write(&mut self, block: &Block, payload: &Payload, control: &Control) -> Result<()> {
        (**self).write(block, payload, control)
    }
    fn finish(&mut self) -> Result<()> {
        (**self).finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SoftwareClock {
    pub block_period: Duration,
    pub consumer_lead: u32,
    pub tolerance: Duration,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub id: RunId,
    pub origin: Time,
    pub max_units: usize,
    pub depth: usize,
    pub byte_budget: usize,
    pub expected_units: Option<u64>,
    pub non_waiting: bool,
    pub clip_unknown_tail: bool,
    pub max_tail_units: u64,
    pub trace_limit: usize,
    pub trace_stride: u64,
    pub software_clock: Option<SoftwareClock>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Parameter {
    pub unit: u64,
    pub stage: usize,
    pub id: u32,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Progress {
    pub produced: u64,
    pub accepted: u64,
    pub processed: u64,
    pub delivered: u64,
    pub rejected: u64,
    pub tail: u64,
}
#[derive(Clone, Debug, Serialize)]
pub struct Mark {
    pub block: Block,
    pub planned_source_ns: Option<u64>,
    pub source_ns: u64,
    pub queued_ns: u64,
    pub compute_start_ns: u64,
    pub compute_end_ns: u64,
    pub ready_ns: u64,
    pub consumed_ns: u64,
    pub target_ns: Option<u64>,
    pub late_ns: u64,
    pub cause: Option<&'static str>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub capabilities: Vec<Capability>,
    pub parameter_count: u64,
    pub recent_parameters: Vec<Parameter>,
    pub id: RunId,
    pub end: End,
    pub progress: Progress,
    pub in_queue_unprocessed: u64,
    pub accepted_undelivered: u64,
    pub not_produced: Option<u64>,
    pub rejected_range: Option<(u64, u64)>,
    pub peaks: [usize; 2],
    pub full_events: [u64; 2],
    pub allocated_media_bytes: usize,
    pub monitor_peak: usize,
    pub monitor_delivered_units: u64,
    pub monitor_missing_from: Option<u64>,
    pub late_blocks: u64,
    pub traces: Vec<Mark>,
    pub elapsed_ns: u64,
}
#[derive(Clone, Debug, Serialize)]
pub enum End {
    Eos,
    Stopped,
    Failed(Fault),
}
