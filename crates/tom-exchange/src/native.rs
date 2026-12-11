//! Compact, exact wire evidence for a finite native source.
use crate::{MediaFormat, MediaIdentity, Result, bad, number, number32, sha, time};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tom_core::{
    ContentRange, Time,
    media::{
        AudioFormat, AudioSignal, Color, MediaObject, MediaOrigin, PixelFormat, SampleFormat,
        Signal,
    },
};

pub const NATIVE_MEDIA: &str = "native-media-1";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NativeInterpretation {
    pub provider: String,
    pub implementation: String,
    pub container: String,
    pub codec: String,
    pub source_start: Option<[String; 2]>,
    pub time_base: Option<[String; 2]>,
    pub channels: Option<String>,
    pub channel_layout: Option<String>,
    pub role: Option<String>,
    pub rule: String,
    pub request_sha256: String,
    pub signal: NativeSignal,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeSignal {
    Audio {
        sample: SampleFormat,
        valid_bits: String,
        rate: String,
        samples: String,
    },
    Visual {
        pixels: PixelFormat,
        width: String,
        height: String,
        rotation: String,
        color: Box<Color>,
        frames: String,
        duration: Option<[String; 2]>,
        grid_sha256: String,
    },
}

impl NativeSignal {
    pub fn shape(&self) -> &'static str {
        match self {
            Self::Audio { .. } => "audio",
            Self::Visual { .. } => "visual",
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        match self {
            Self::Audio {
                sample,
                valid_bits,
                rate,
                samples,
            } => {
                AudioSignal {
                    format: AudioFormat {
                        sample: *sample,
                        rate: number32(rate)?,
                        valid_bits: number32(valid_bits)?
                            .try_into()
                            .map_err(|_| bad("valid bits"))?,
                    },
                    frames: number(samples)?,
                }
                .byte_len()?;
            }
            Self::Visual {
                pixels,
                width,
                height,
                rotation,
                color,
                frames,
                duration,
                grid_sha256,
            } => {
                sha(grid_sha256)?;
                let count = number(frames)?;
                let width = u64::from(number32(width)?);
                let height = u64::from(number32(height)?);
                if width == 0
                    || height == 0
                    || !matches!(number32(rotation)?, 0 | 90 | 180 | 270)
                    || width
                        .checked_mul(height)
                        .and_then(|n| n.checked_mul(pixels.bytes()))
                        .and_then(|n| n.checked_mul(count.max(1)))
                        .is_none()
                    || (count == 0) != duration.is_none()
                    || duration
                        .as_ref()
                        .map(time)
                        .transpose()?
                        .is_some_and(|t| t <= Time::ZERO)
                {
                    return Err(bad("native Visual dimensions or timing"));
                }
                check_labels(
                    [
                        &color.primaries,
                        &color.transfer,
                        &color.matrix,
                        &color.range,
                        &color.interpretation,
                    ]
                    .into_iter()
                    .filter_map(Option::as_deref),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn contains(&self, range: &ContentRange) -> Result<()> {
        match (self, range) {
            (Self::Audio { samples, .. }, ContentRange::AudioSamples { end, .. })
                if *end <= number(samples)? =>
            {
                Ok(())
            }
            (Self::Visual { frames, .. }, ContentRange::VisualFrames { end, .. })
                if *end <= number(frames)? =>
            {
                Ok(())
            }
            (
                Self::Visual {
                    duration: Some(duration),
                    ..
                },
                ContentRange::VisualTime(span),
            ) if span.end() <= time(duration)? => Ok(()),
            (
                Self::Visual { width, height, .. },
                ContentRange::VisualPixels {
                    x,
                    y,
                    width: w,
                    height: h,
                },
            ) if u64::from(*x) + u64::from(*w) <= u64::from(number32(width)?)
                && u64::from(*y) + u64::from(*h) <= u64::from(number32(height)?) =>
            {
                Ok(())
            }
            _ => Err(bad("range outside native media")),
        }
    }
}

impl NativeInterpretation {
    pub(super) fn validate(&self, channel: Option<&str>) -> Result<()> {
        sha(&self.request_sha256)?;
        check_labels(
            [
                self.provider.as_str(),
                &self.implementation,
                &self.container,
                &self.codec,
                &self.rule,
            ]
            .into_iter()
            .chain(
                [self.channel_layout.as_deref(), self.role.as_deref()]
                    .into_iter()
                    .flatten(),
            ),
        )?;
        if let Some(value) = &self.source_start {
            time(value)?;
        }
        if self
            .time_base
            .as_ref()
            .map(time)
            .transpose()?
            .is_some_and(|t| t <= Time::ZERO)
        {
            return Err(bad("native time base"));
        }
        match (&self.signal, channel, self.channels.as_deref()) {
            (NativeSignal::Audio { .. }, Some(index), Some(channels))
                if number32(index)? < number32(channels)? => {}
            (NativeSignal::Visual { .. }, None, None)
                if self.channel_layout.is_none() && self.role.is_none() => {}
            _ => return Err(bad("native channel selection")),
        }
        self.signal.validate()
    }
}

fn check_labels<'a>(values: impl Iterator<Item = &'a str>) -> Result<()> {
    if values
        .into_iter()
        .any(|s| s.trim().is_empty() || s.len() > 512)
    {
        return Err(bad("native evidence label"));
    }
    Ok(())
}

pub fn time_pair(time: Time) -> [String; 2] {
    let (a, b) = time.parts();
    [a.to_string(), b.to_string()]
}

pub fn decode_sha(value: &str) -> Result<[u8; 32]> {
    sha(value)?;
    let mut bytes = [0; 32];
    for (i, out) in bytes.iter_mut().enumerate() {
        *out =
            u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| bad("invalid SHA-256"))?;
    }
    Ok(bytes)
}

pub fn hex_sha(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|value| format!("{value:02x}")).collect()
}

impl MediaIdentity {
    /// Encode only source evidence that another authority can independently decode.
    pub fn from_native(value: &MediaObject) -> Result<Self> {
        let MediaOrigin::Source(source) = &value.origin else {
            return Err(bad("native source evidence required"));
        };
        let signal = match &value.signal {
            Signal::Audio(audio) => NativeSignal::Audio {
                sample: audio.format.sample,
                valid_bits: audio.format.valid_bits.to_string(),
                rate: audio.format.rate.to_string(),
                samples: audio.frames.to_string(),
            },
            Signal::Visual(visual) => NativeSignal::Visual {
                pixels: visual.pixels,
                width: visual.width.to_string(),
                height: visual.height.to_string(),
                rotation: visual.rotation.to_string(),
                color: Box::new(visual.color.clone()),
                frames: visual.boundaries.len().saturating_sub(1).to_string(),
                duration: visual.boundaries.last().copied().map(time_pair),
                grid_sha256: format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(
                        &visual
                            .boundaries
                            .iter()
                            .copied()
                            .map(time_pair)
                            .collect::<Vec<_>>()
                    )?)
                ),
            },
        };
        let identity = Self {
            container_sha256: hex_sha(&source.container_sha256),
            decoded_sha256: hex_sha(&value.sha256),
            stream: source.stream.stream.to_string(),
            channel: source.channel.map(|n| n.to_string()),
            format: MediaFormat::Native {
                interpretation: Box::new(NativeInterpretation {
                    provider: source.provider.clone(),
                    implementation: source.implementation.clone(),
                    container: source.container.clone(),
                    codec: source.stream.codec.clone(),
                    source_start: source.stream.source_start.map(time_pair),
                    time_base: source.stream.time_base.map(time_pair),
                    channels: source.stream.channel_count.map(|n| n.to_string()),
                    channel_layout: source.stream.channel_layout.clone(),
                    role: source.role.clone(),
                    rule: source.interpretation.clone(),
                    request_sha256: hex_sha(&value.request_sha256),
                    signal,
                }),
            },
        };
        identity.validate()?;
        Ok(identity)
    }
}
