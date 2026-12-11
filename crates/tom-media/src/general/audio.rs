use super::*;
use crate::Error;
use std::io::{Read, Seek, SeekFrom};
use tom_core::Time;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    Exact,
    NearestEven,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clipping {
    Reject,
    Saturate,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioOutput {
    pub sample: SampleFormat,
    pub rounding: Rounding,
    pub clipping: Clipping,
}

/// Parameters belong to a configured mechanical calculation. Every run starts from zero state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AudioOperation {
    Copy,
    Gain {
        #[serde(with = "super::wire::exact_time")]
        factor: Time,
    },
    Mix,
    Resample {
        rate: u32,
    },
    Delay {
        frames: u32,
        extend: bool,
    },
    OnePole {
        #[serde(with = "super::wire::exact_time")]
        alpha: Time,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct AudioExtent {
    pub latency: u32,
    pub tail: u32,
}

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

pub struct AudioInput {
    pub signal: AudioSignal,
    pub range: std::ops::Range<u64>,
    pub data: Box<dyn ReadSeek>,
}

impl AudioOperation {
    pub fn layout(self, channels: usize) -> Result<AudioExtent> {
        let factor = |v: Time| {
            let (n, d) = v.parts();
            n as f64 / d as f64
        };
        match (self, channels) {
            (Self::Mix, 2..=32) | (Self::Copy, 1) => {}
            (Self::Resample { rate }, 1) if (8000..=192000).contains(&rate) => {}
            (Self::Gain { factor: gain }, 1) if factor(gain).abs() <= 16.0 => {}
            (Self::OnePole { alpha }, 1) if factor(alpha) > 0.0 && factor(alpha) <= 1.0 => {}
            (Self::Delay { frames, extend }, 1) if (1..=192_000).contains(&frames) => {
                return Ok(AudioExtent {
                    latency: frames,
                    tail: if extend { frames } else { 0 },
                });
            }
            _ => {
                return Err(Error::Unsupported(
                    "audio operation parameters or signal count",
                ));
            }
        }
        Ok(AudioExtent {
            latency: 0,
            tail: 0,
        })
    }
}

fn sample_as_f64(bytes: &[u8], format: SampleFormat) -> f64 {
    match format {
        SampleFormat::S16Le => f64::from(i16::from_le_bytes(bytes.try_into().unwrap())) / 32768.0,
        SampleFormat::S24Le => {
            f64::from(i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]])) / 2147483648.0
        }
        SampleFormat::S32Le => {
            f64::from(i32::from_le_bytes(bytes.try_into().unwrap())) / 2147483648.0
        }
        SampleFormat::F32Le => f64::from(f32::from_le_bytes(bytes.try_into().unwrap())),
        SampleFormat::F64Le => f64::from_le_bytes(bytes.try_into().unwrap()),
    }
}

/// Encodes a normalized sample under the caller's explicit conversion conditions.
fn encode_sample(value: f64, format: AudioOutput, target: &mut [u8]) -> Result<()> {
    if !value.is_finite() {
        return Err(Error::Invalid("non-finite sample".into()));
    }
    let exact = format.rounding == Rounding::Exact;
    match format.sample {
        SampleFormat::F64Le => target.copy_from_slice(&value.to_le_bytes()),
        SampleFormat::F32Le => {
            let truncated = value as f32;
            if !truncated.is_finite() || (exact && f64::from(truncated) != value) {
                return Err(Error::Invalid(
                    "F32 conversion would lose the declared precision".into(),
                ));
            }
            target.copy_from_slice(&truncated.to_le_bytes());
        }
        repr => {
            let scale = (1u64 << (repr.bits() - 1)) as f64;
            let scaled = value * scale;
            let rounded = scaled.round_ties_even();
            if exact && (rounded != scaled || (value == 0.0 && value.is_sign_negative())) {
                return Err(Error::Invalid(
                    "integer conversion would lose the declared precision".into(),
                ));
            }
            if (rounded < -scale || rounded >= scale)
                && (exact || format.clipping == Clipping::Reject)
            {
                return Err(Error::Invalid("sample exceeds the output range".into()));
            }
            let bytes = (rounded.clamp(-scale, scale - 1.0) as i32).to_le_bytes();
            target.copy_from_slice(&bytes[..repr.bytes()]);
        }
    }
    Ok(())
}

/// Validates finite floating samples and left alignment of packed integer precision.
pub fn validate_audio(r: &mut dyn Read, spec: AudioSignal, cancel: &Cancel) -> Result<()> {
    let repr = spec.format.sample;
    let padding = repr.bits() - spec.format.valid_bits;
    if !repr.floating() && padding == 0 {
        return Ok(());
    }
    let mut raw = vec![0; 4096 * repr.bytes()];
    let mut remaining = spec.frames;
    while remaining != 0 {
        cancel.check()?;
        let frames = remaining.min(4096) as usize;
        let block = &mut raw[..frames * repr.bytes()];
        r.read_exact(block)?;
        for bytes in block.chunks_exact(repr.bytes()) {
            let good = if repr.floating() {
                sample_as_f64(bytes, repr).is_finite()
            } else {
                let mut low = [0; 4];
                low[..repr.bytes()].copy_from_slice(bytes);
                u32::from_le_bytes(low).trailing_zeros() >= u32::from(padding)
            };
            if !good {
                return Err(Error::Invalid("non-canonical audio sample".into()));
            }
        }
        remaining -= frames as u64;
    }
    Ok(())
}

struct Cursor {
    input: AudioInput,
    scratch: Vec<u8>,
}
impl Cursor {
    fn block(&mut self, count: usize) -> Result<&[u8]> {
        let size = count * self.input.signal.format.sample.bytes();
        self.input.data.read_exact(&mut self.scratch[..size])?;
        Ok(&self.scratch[..size])
    }
}

pub struct AudioExecution<'a> {
    pub operation: AudioOperation,
    pub output: AudioOutput,
    pub block_frames: usize,
    pub memory_bytes: u64,
    pub cancel: &'a Cancel,
}

impl AudioExecution<'_> {
    pub fn run(
        &self,
        inputs: Vec<AudioInput>,
        writer: &mut dyn Write,
        mut progress: impl FnMut(u64),
    ) -> Result<AudioSignal> {
        let first = inputs.first().ok_or(Error::Unsupported("audio inputs"))?;
        let frames = first
            .range
            .end
            .checked_sub(first.range.start)
            .filter(|&n| n > 0)
            .ok_or(Error::Unsupported("empty audio range"))?;
        let rate = first.signal.format.rate;
        if let AudioOperation::Resample { rate: output_rate } = self.operation {
            let mut inputs = inputs.into_iter();
            if inputs.len() != 1 {
                return Err(Error::Unsupported("one signal required for resampling"));
            }
            return self.resample(inputs.next().unwrap(), output_rate, writer, progress);
        }
        let extent = self.operation.layout(inputs.len())?;
        let rounded_len = frames
            .checked_add(u64::from(extent.tail))
            .ok_or(Error::Limit)?;
        let limit = (self.block_frames as u64)
            .checked_mul((inputs.len() as u64 + 2) * 8)
            .and_then(|n| n.checked_add(u64::from(extent.latency) * 8))
            .ok_or(Error::Limit)?;
        if !(1..=65_536).contains(&self.block_frames) || limit > self.memory_bytes {
            return Err(Error::Limit);
        }
        let sample = self.output.sample;
        let spec = AudioSignal {
            format: AudioFormat {
                sample,
                valid_bits: sample.bits(),
                rate,
            },
            frames: rounded_len,
        };
        let mut cursors = Vec::with_capacity(inputs.len());
        for mut input in inputs {
            input.signal.byte_len()?;
            if input.range.end.checked_sub(input.range.start) != Some(frames)
                || input.range.end > input.signal.frames
                || input.signal.format.rate != rate
            {
                return Err(Error::Unsupported(
                    "aligned ranges and equal sample rates required",
                ));
            }
            let width = input.signal.format.sample.bytes();
            input
                .data
                .seek(SeekFrom::Start(input.range.start * width as u64))?;
            cursors.push(Cursor {
                input,
                scratch: vec![0; self.block_frames * width],
            });
        }

        let mut signal = vec![0.0; self.block_frames];
        let mut output = vec![0; self.block_frames * sample.bytes()];
        let mut ring = vec![0.0; extent.latency as usize];
        let mut at = 0;
        let mut prior = 0.0;
        let ratio = |value: Time| {
            let (n, d) = value.parts();
            n as f64 / d as f64
        };
        let coefficient = match self.operation {
            AudioOperation::Gain { factor } => ratio(factor),
            AudioOperation::OnePole { alpha } => ratio(alpha),
            _ => 1.0,
        };
        let mut done = 0u64;
        while done < rounded_len {
            self.cancel.check()?;
            let count = (rounded_len - done).min(self.block_frames as u64) as usize;
            let actual = frames.saturating_sub(done).min(count as u64) as usize;
            signal[..count].fill(0.0);
            for (i, cursor) in cursors.iter_mut().enumerate() {
                let repr = cursor.input.signal.format.sample;
                for (slot, raw) in signal
                    .iter_mut()
                    .zip(cursor.block(actual)?.chunks_exact(repr.bytes()))
                {
                    let value = sample_as_f64(raw, repr);
                    if i == 0 {
                        *slot = value;
                    } else {
                        *slot += value;
                    }
                }
            }
            for (&source, target) in signal[..count]
                .iter()
                .zip(output.chunks_exact_mut(sample.bytes()))
            {
                let value = match self.operation {
                    AudioOperation::Copy | AudioOperation::Mix => source,
                    AudioOperation::Resample { .. } => {
                        unreachable!("resampling has its own block cursor")
                    }
                    AudioOperation::Gain { .. } => source * coefficient,
                    AudioOperation::OnePole { .. } => {
                        prior = source * coefficient + prior * (1.0 - coefficient);
                        prior
                    }
                    AudioOperation::Delay { .. } => {
                        let old = std::mem::replace(&mut ring[at], source);
                        at = (at + 1) % ring.len();
                        old
                    }
                };
                encode_sample(value, self.output, target)?;
            }
            writer.write_all(&output[..count * sample.bytes()])?;
            done += count as u64;
            progress(done);
        }
        Ok(spec)
    }
    // Zero-order hold. Output j selects floor(j * input_rate / output_rate).
    // Ceil preserves source coverage. There is zero delay and no filter tail.
    fn resample(
        &self,
        mut input: AudioInput,
        rate: u32,
        out: &mut dyn Write,
        mut progress: impl FnMut(u64),
    ) -> Result<AudioSignal> {
        let _ = self.operation.layout(1)?;
        input.signal.byte_len()?;
        let first = input.range.start;
        let last = input.range.end;
        if first >= last || last > input.signal.frames {
            return Err(Error::Unsupported("audio resampling range"));
        }
        let source_rate = u128::from(input.signal.format.rate);
        let count = (u128::from(last - first) * u128::from(rate)).div_ceil(source_rate);
        let frames = u64::try_from(count).map_err(|_| Error::Limit)?;
        let sample = self.output.sample;
        let src = input.signal.format.sample;
        let block = self.block_frames;
        if !(1..=65_536).contains(&block) || block as u64 * 16 > self.memory_bytes {
            return Err(Error::Limit);
        }
        let mut bytes = vec![0u8; block * src.bytes()];
        let mut result = vec![0u8; block * sample.bytes()];
        let mut base = last;
        let mut end = last;
        let mut offset = 0u64;
        while offset < frames {
            self.cancel.check()?;
            let n = (frames - offset).min(block as u64) as usize;
            for (j, target) in result[..n * sample.bytes()]
                .chunks_exact_mut(sample.bytes())
                .enumerate()
            {
                let i = first
                    + ((u128::from(offset + j as u64) * source_rate) / u128::from(rate)) as u64;
                if i < base || i >= end {
                    base = i;
                    end = last.min(i.saturating_add(block as u64));
                    input
                        .data
                        .seek(SeekFrom::Start(base * src.bytes() as u64))?;
                    input
                        .data
                        .read_exact(&mut bytes[..(end - base) as usize * src.bytes()])?;
                }
                let j = (i - base) as usize * src.bytes();
                let value = sample_as_f64(&bytes[j..j + src.bytes()], src);
                encode_sample(value, self.output, target)?;
            }
            out.write_all(&result[..n * sample.bytes()])?;
            offset += n as u64;
            progress(offset);
        }
        Ok(AudioSignal {
            format: AudioFormat {
                sample,
                valid_bits: sample.bits(),
                rate,
            },
            frames,
        })
    }
}
