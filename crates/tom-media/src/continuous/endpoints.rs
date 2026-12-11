use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

/// Streaming RIFF/WAVE provider for PCM16 and IEEE float32.
pub struct WaveSource {
    input: BufReader<File>,
    format: Format,
    remaining: u64,
    data_start: u64,
    bits: u16,
    scratch: Vec<u8>,
}
impl WaveSource {
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_file(File::open(path)?)
    }

    /// Read WAVE from an already opened regular file. The host supplies its authorization.
    pub fn from_file(file: File) -> Result<Self> {
        let file_len = file.metadata()?.len();
        let mut input = BufReader::new(file);
        input.seek(SeekFrom::Start(0))?;
        let mut header = [0; 12];
        input.read_exact(&mut header)?;
        let riff_end = 8 + u64::from(word(&header[4..8]));
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || riff_end > file_len {
            return Err(invalid("invalid RIFF/WAVE header"));
        }
        let mut spec = None;
        for _ in 0..4096 {
            let mut chunk = [0; 8];
            input.read_exact(&mut chunk)?;
            let size = u64::from(word(&chunk[4..]));
            let offset = input.stream_position()?;
            let end = offset + size + size % 2;
            if end > riff_end {
                return Err(invalid("WAVE chunk exceeds RIFF length"));
            }
            match &chunk[..4] {
                b"fmt " if size >= 16 => {
                    let mut fmt = [0; 16];
                    input.read_exact(&mut fmt)?;
                    let tag = half(&fmt[..2]);
                    let channels = half(&fmt[2..4]);
                    let rate = word(&fmt[4..8]);
                    let bits = half(&fmt[14..16]);
                    let align = half(&fmt[12..14]);
                    if !matches!((tag, bits), (1, 16) | (3, 32))
                        || channels == 0
                        || u32::from(align) != u32::from(channels) * u32::from(bits / 8)
                        || rate == 0
                        || rate.checked_mul(align.into()) != Some(word(&fmt[8..12]))
                    {
                        return Err(invalid("unsupported PCM WAVE interpretation"));
                    }
                    spec = Some((rate, channels, bits, align));
                }
                b"data" => {
                    let (rate, channels, bits, align) =
                        spec.ok_or_else(|| invalid("missing WAVE format"))?;
                    if size % u64::from(align) != 0 {
                        return Err(invalid("incomplete PCM frame"));
                    }
                    return Ok(Self {
                        input,
                        format: Format::Audio { rate, channels },
                        remaining: size / u64::from(align),
                        data_start: offset,
                        bits,
                        scratch: Vec::new(),
                    });
                }
                _ => (),
            }
            input.seek(SeekFrom::Start(end))?;
        }
        Err(Fault::Limit)
    }

    /// Expose verified, packed PCM16 to the streaming mixer without a conversion
    /// through its generic F32 endpoint.
    pub(crate) fn pcm16_at(self, sample: u64, rate: u32, channels: u16) -> Result<File> {
        let (mut file, offset) = self.pcm16_location(sample, rate, channels)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(file)
    }

    pub(crate) fn pcm16_location(
        self,
        sample: u64,
        rate: u32,
        channels: u16,
    ) -> Result<(File, u64)> {
        if self.bits != 16
            || self.format != (Format::Audio { rate, channels })
            || sample >= self.remaining
        {
            return Err(invalid("incompatible WAVE input plan"));
        }
        let offset = sample
            .checked_mul(u64::from(channels) * 2)
            .and_then(|bytes| bytes.checked_add(self.data_start))
            .ok_or(Fault::Limit)?;
        Ok((self.input.into_inner(), offset))
    }

    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}
/// Verified private Provider copy for an already selected mono WAVE member.
pub struct BoundWave {
    source: WaveSource,
    _binding: crate::BoundFile,
}
impl BoundWave {
    pub(crate) fn from_binding(source: WaveSource, binding: crate::BoundFile) -> Self {
        Self {
            source,
            _binding: binding,
        }
    }
    pub fn remaining(&self) -> u64 {
        self.source.remaining()
    }
}
impl Source for BoundWave {
    fn format(&self) -> Format {
        self.source.format()
    }
    fn read(&mut self, block: &mut Payload, control: &Control) -> Result<Option<Input>> {
        self.source.read(block, control)
    }
}

fn half(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes.try_into().unwrap())
}
fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap())
}

impl Source for WaveSource {
    fn format(&self) -> Format {
        self.format
    }
    fn read(&mut self, data: &mut Payload, control: &Control) -> Result<Option<Input>> {
        control.check()?;
        if self.remaining == 0 {
            return Ok(None);
        }
        let Format::Audio { channels, .. } = self.format else {
            unreachable!()
        };
        let channels = usize::from(channels);
        let dst = data.audio()?;
        let units = self.remaining.min((dst.len() / channels) as u64) as usize;
        let width = usize::from(self.bits / 8);
        self.scratch.resize(units * channels * width, 0);
        self.input.read_exact(&mut self.scratch)?;
        for (value, bytes) in dst.iter_mut().zip(self.scratch.chunks_exact(width)) {
            *value = if width == 4 {
                f32::from_le_bytes(bytes.try_into().unwrap())
            } else {
                f32::from(i16::from_le_bytes(bytes.try_into().unwrap())) / 32768.0
            };
        }
        self.remaining -= units as u64;
        Ok(Some(Input {
            units,
            interval: None,
        }))
    }
}

static STAGE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize)]
pub struct AudioReceipt {
    pub frames: u64,
    pub sha256_f32le: String,
}

#[derive(Clone, Default)]
pub struct WaveReceipt(Arc<Mutex<Option<AudioReceipt>>>);
impl WaveReceipt {
    pub fn published(&self) -> Option<AudioReceipt> {
        self.0.lock().unwrap().clone()
    }
}

/// Writes a float WAV using a same-directory stage; publication cannot overwrite an existing file.
pub struct FloatWav {
    destination: PathBuf,
    temporary: PathBuf,
    output: Option<BufWriter<File>>,
    rate: u32,
    channels: u16,
    bytes: u32,
    digest: Sha256,
    receipt: WaveReceipt,
}
impl FloatWav {
    pub fn receipt(&self) -> WaveReceipt {
        self.receipt.clone()
    }
    pub fn create(destination: &Path, format: Format) -> Result<Self> {
        let Format::Audio { rate, channels } = format else {
            return Err(invalid("WAVE requires PCM"));
        };
        let align = u32::from(channels) * 4;
        if rate == 0
            || align == 0
            || align > u32::from(u16::MAX)
            || rate.checked_mul(align).is_none()
        {
            return Err(invalid("invalid WAVE format"));
        }
        if destination.try_exists()? {
            return Err(invalid("output already exists"));
        }
        let parent = destination
            .parent()
            .ok_or_else(|| invalid("output requires parent"))?;
        let (output, temporary) = loop {
            let temporary = parent.join(format!(
                ".tom-stream-{}-{}",
                std::process::id(),
                STAGE_ID.fetch_add(1, Relaxed)
            ));
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
            {
                Ok(file) => break (file, temporary),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };
        let mut sink = Self {
            destination: destination.to_owned(),
            temporary,
            output: Some(BufWriter::new(output)),
            rate,
            channels,
            bytes: 0,
            digest: Sha256::new(),
            receipt: WaveReceipt::default(),
        };
        sink.output.as_mut().unwrap().write_all(&[0; 44])?;
        Ok(sink)
    }
}
impl Sink for FloatWav {
    fn write(&mut self, block: &Block, data: &Payload, control: &Control) -> Result<()> {
        control.check()?;
        let samples = data.audio_samples(block.units * usize::from(self.channels))?;
        let bytes = u32::try_from(samples.len() * 4).map_err(|_| Fault::Limit)?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|n| *n <= u32::MAX - 36)
            .ok_or(Fault::Limit)?;
        let file = self
            .output
            .as_mut()
            .ok_or_else(|| invalid("WAVE already closed"))?;
        for sample in samples {
            let bytes = sample.to_le_bytes();
            file.write_all(&bytes)?;
            self.digest.update(bytes);
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        let mut output = self
            .output
            .take()
            .ok_or_else(|| invalid("WAVE already closed"))?;
        output.seek(SeekFrom::Start(0))?;
        let align = self.channels * 4;
        output.write_all(b"RIFF")?;
        output.write_all(&(self.bytes + 36).to_le_bytes())?;
        output.write_all(b"WAVEfmt ")?;
        output.write_all(&16_u32.to_le_bytes())?;
        output.write_all(&3_u16.to_le_bytes())?;
        output.write_all(&self.channels.to_le_bytes())?;
        output.write_all(&self.rate.to_le_bytes())?;
        output.write_all(&(self.rate * u32::from(align)).to_le_bytes())?;
        output.write_all(&align.to_le_bytes())?;
        output.write_all(&32_u16.to_le_bytes())?;
        output.write_all(b"data")?;
        output.write_all(&self.bytes.to_le_bytes())?;
        output.flush()?;
        output.get_ref().sync_all()?;
        std::fs::hard_link(&self.temporary, &self.destination)?;
        *self.receipt.0.lock().unwrap() = Some(AudioReceipt {
            frames: u64::from(self.bytes / u32::from(align)),
            sha256_f32le: format!("{:x}", self.digest.clone().finalize()),
        });
        Ok(())
    }
}
impl Drop for FloatWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.temporary);
    }
}

/// Process from the origin and consume only a selected Audio sample window.
pub struct ReplayWindow<S> {
    sink: S,
    range: Range<u64>,
    rate: u32,
    channels: u16,
    remaining: u64,
}
impl<S: Sink> ReplayWindow<S> {
    pub fn new(
        sink: S,
        range: Range<u64>,
        format: Format,
        declarations: &[Capability],
    ) -> Result<Self> {
        let Format::Audio { rate, channels } = format else {
            return Err(invalid("Audio replay required"));
        };
        if range.is_empty()
            || declarations
                .iter()
                .any(|c| c.history == History::ConfigurationOnly)
        {
            return Err(invalid("origin replay unavailable"));
        }
        let remaining = range.end - range.start;
        Ok(Self {
            sink,
            range,
            rate,
            channels,
            remaining,
        })
    }
}
impl<S: Sink> Sink for ReplayWindow<S> {
    fn validate_history(&self, upstream: &[Capability]) -> Result<()> {
        if upstream
            .iter()
            .any(|stage| stage.history == History::ConfigurationOnly)
        {
            return Err(invalid(
                "origin replay unavailable for upstream computation",
            ));
        }
        self.sink.validate_history(upstream)
    }
    fn write(&mut self, block: &Block, data: &Payload, control: &Control) -> Result<()> {
        if block.tail {
            return Ok(());
        }
        let start = self.range.start.max(block.start);
        let end = self.range.end.min(block.start + block.units as u64);
        if end <= start {
            return Ok(());
        }
        let channels = usize::from(self.channels);
        let a = (start - block.start) as usize;
        let b = (end - block.start) as usize;
        let time = |n: usize| -> Result<Time> {
            Ok(block
                .interval
                .start()
                .checked_add(Time::new(n as i64, i64::from(self.rate))?)?)
        };
        let interval = Span::new(time(a)?, time(b)?)?;
        self.sink.write(
            &Block {
                start,
                units: b - a,
                interval,
                ..*block
            },
            &Payload::Audio(data.audio_samples(b * channels)?[a * channels..].to_vec()),
            control,
        )?;
        self.remaining -= end - start;
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        if self.remaining != 0 {
            return Err(invalid("incomplete replay window"));
        }
        self.sink.finish()
    }
}

/// Deterministic tapped delay: output = dry + gain * input[n-delay]; zero initial history.
pub struct Delay {
    frames: usize,
    gain: f32,
    channels: usize,
    cursor: usize,
    history: Vec<f32>,
}
impl Delay {
    pub fn new(frames: usize, gain: f32) -> Result<Self> {
        if frames == 0 || frames > 192_000 || !gain.is_finite() || gain.abs() > 1.0 {
            return Err(invalid("delay configuration"));
        }
        Ok(Self {
            frames,
            gain,
            channels: 0,
            cursor: 0,
            history: Vec::new(),
        })
    }
}
impl Computation for Delay {
    fn negotiate(&self, format: Format, max_units: usize) -> Result<()> {
        format.block_bytes(max_units)?;
        let Format::Audio { channels, .. } = format else {
            return Err(invalid("delay requires Audio"));
        };
        if self.frames * usize::from(channels) > 1_536_000 {
            return Err(Fault::Limit);
        }
        Ok(())
    }
    fn capability(&self) -> Capability {
        Capability {
            id: "tom.continuous.tapped-delay".into(),
            version: "1".into(),
            history: History::OriginReplay,
            tail: Tail::Finite(self.frames as u64),
            delay_samples: 0,
        }
    }
    fn activate(&mut self, format: Format, _: usize, _: &Control) -> Result<()> {
        let Format::Audio { channels, .. } = format else {
            return Err(invalid("delay requires Audio"));
        };
        self.channels = usize::from(channels);
        let size = self
            .frames
            .checked_mul(self.channels)
            .filter(|n| *n <= 1_536_000)
            .ok_or(Fault::Limit)?;
        self.history.resize(size, 0.0);
        self.history.fill(0.0);
        self.cursor = 0;
        Ok(())
    }
    fn process(&mut self, block: &Block, data: &mut Payload, _: &Control) -> Result<()> {
        if self.history.is_empty() {
            return Err(invalid("delay inactive"));
        }
        for sample in &mut data.audio()?[..block.units * self.channels] {
            let delayed = std::mem::replace(&mut self.history[self.cursor], *sample);
            *sample += self.gain * delayed;
            self.cursor += 1;
            if self.cursor == self.history.len() {
                self.cursor = 0;
            }
        }
        Ok(())
    }
    fn parameter(&mut self, id: u32, value: f64, _: &Control) -> Result<()> {
        if id != 0 || !(-1.0..=1.0).contains(&value) {
            return Err(invalid("delay gain"));
        }
        self.gain = value as f32;
        Ok(())
    }
    fn deactivate(&mut self, _: &Control) -> Result<()> {
        self.history.clear();
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GapPolicy {
    Silence,
    Reject,
}

struct Lane {
    source: Box<dyn Source>,
    span: Range<u64>,
    scratch: Payload,
    read: usize,
    length: usize,
}
impl Lane {
    fn add(
        &mut self,
        destination: &mut [f32],
        start: u64,
        channels: usize,
        control: &Control,
    ) -> Result<()> {
        let end = start + (destination.len() / channels) as u64;
        let first = start.max(self.span.start);
        let stop = end.min(self.span.end);
        if stop <= first {
            return Ok(());
        }
        let begin = (first - start) as usize * channels;
        let limit = (stop - start) as usize * channels;
        let mut used = begin;
        while used < limit {
            if self.read == self.length {
                let Some(input) = self.source.read(&mut self.scratch, control)? else {
                    return Err(invalid("Audio lane ended within declared coverage"));
                };
                let remaining =
                    (self.span.end - first) as u128 * channels as u128 - (used - begin) as u128;
                self.length = input.units.checked_mul(channels).ok_or(Fault::Limit)?;
                self.scratch.audio_samples(self.length)?;
                if self.length == 0 || self.length as u128 > remaining || input.interval.is_some() {
                    return Err(invalid("Audio lane violates declared coverage"));
                }
                self.read = 0;
            }
            let n = (limit - used).min(self.length - self.read);
            let samples = self.scratch.audio_samples(self.length)?;
            for (dst, &src) in destination[used..used + n]
                .iter_mut()
                .zip(&samples[self.read..self.read + n])
            {
                *dst += src;
            }
            self.read += n;
            used += n;
        }
        Ok(())
    }
}

/// Two compatible decoded Audio inputs on an explicit common sample grid.
pub struct AlignedAudio {
    format: Format,
    lanes: [Lane; 2],
    end: u64,
    index: u64,
    capacity: usize,
}
impl AlignedAudio {
    pub fn new(
        a: (Box<dyn Source>, Range<u64>),
        b: (Box<dyn Source>, Range<u64>),
        capacity: usize,
        gaps: GapPolicy,
    ) -> Result<Self> {
        let format = a.0.format();
        if !matches!(format, Format::Audio { .. })
            || format != b.0.format()
            || a.1.is_empty()
            || b.1.is_empty()
        {
            return Err(invalid("incompatible Audio lanes"));
        }
        let end = a.1.end.max(b.1.end);
        if gaps == GapPolicy::Reject && (a.1 != b.1 || a.1.start != 0) {
            return Err(invalid("missing Audio lane coverage"));
        }
        let bytes = format.block_bytes(capacity)?;
        if bytes > 16 * 1024 * 1024 {
            return Err(Fault::Limit);
        }
        let lane = |(source, span)| -> Result<Lane> {
            Ok(Lane {
                source,
                span,
                scratch: Payload::allocate(format, bytes)?,
                read: 0,
                length: 0,
            })
        };
        Ok(Self {
            format,
            lanes: [lane(a)?, lane(b)?],
            end,
            index: 0,
            capacity,
        })
    }
}
impl Source for AlignedAudio {
    fn format(&self) -> Format {
        self.format
    }
    fn read(&mut self, data: &mut Payload, control: &Control) -> Result<Option<Input>> {
        if self.index == self.end {
            return Ok(None);
        }
        let Format::Audio { channels, .. } = self.format else {
            unreachable!()
        };
        let channels = usize::from(channels);
        let data = data.audio()?;
        let n =
            (self.end - self.index).min(self.capacity.min(data.len() / channels) as u64) as usize;
        let dst = &mut data[..n * channels];
        dst.fill(0.0);
        for lane in &mut self.lanes {
            lane.add(dst, self.index, channels, control)?;
        }
        self.index += n as u64;
        Ok(Some(Input {
            units: n,
            interval: None,
        }))
    }
}

/// Synchronous required branches. Both acknowledge each media block before main delivery advances.
pub struct RequiredBranches<A, B>(pub A, pub B);
impl<A: Sink, B: Sink> Sink for RequiredBranches<A, B> {
    fn validate_history(&self, upstream: &[Capability]) -> Result<()> {
        self.0.validate_history(upstream)?;
        self.1.validate_history(upstream)
    }
    fn write(&mut self, block: &Block, payload: &Payload, control: &Control) -> Result<()> {
        self.0.write(block, payload, control)?;
        self.1.write(block, payload, control)
    }
    fn finish(&mut self) -> Result<()> {
        self.0.finish()?;
        self.1.finish()
    }
}
