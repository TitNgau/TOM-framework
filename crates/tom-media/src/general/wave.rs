use super::*;
use crate::Error;
use std::io::Read;

/// Standard WAVE speaker order as defined by the channel mask.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveLayout {
    Mono,
    Stereo,
    Surround51,
}
impl WaveLayout {
    pub fn roles(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["mono"],
            Self::Stereo => &["front-left", "front-right"],
            Self::Surround51 => &[
                "front-left",
                "front-right",
                "front-center",
                "lfe",
                "back-left",
                "back-right",
            ],
        }
    }
    fn mask(self) -> u32 {
        match self {
            Self::Mono => 4,
            Self::Stereo => 3,
            Self::Surround51 => 0x3f,
        }
    }
}

/// Interleaves explicitly ordered signals. Sample representations and channel count never change.
pub fn export_wave(
    paths: &[&Path],
    spec: AudioSignal,
    layout: WaveLayout,
    destination: &Path,
    max: u64,
    cancel: &Cancel,
) -> Result<u64> {
    let fmt = spec.format;
    let sample = fmt.sample;
    let width = sample.bytes();
    let channels = layout.roles().len();
    if channels != paths.len()
        || fmt.valid_bits != fmt.sample.bits()
        || sample == SampleFormat::F64Le
    {
        return Err(Error::Unsupported("WAVE channel assignment or precision"));
    }
    let data = spec
        .byte_len()?
        .checked_mul(channels as u64)
        .ok_or(Error::Limit)?;
    let data32 = u32::try_from(data).map_err(|_| Error::Limit)?;
    let alignment = (channels * width) as u16;
    let bytes_per_second = fmt
        .rate
        .checked_mul(u32::from(alignment))
        .ok_or(Error::Limit)?;
    // RIFF-size excludes the RIFF chunk identifier and its four-byte size field.
    let base = if sample.floating() { 72u32 } else { 60u32 };
    let riff = base
        .checked_add(data32)
        .and_then(|n| n.checked_add(data32 % 2))
        .ok_or(Error::Limit)?;
    let total = u64::from(riff) + 8;
    if total > max {
        return Err(Error::Limit);
    }
    let mut files = paths
        .iter()
        .map(std::fs::File::open)
        .collect::<std::io::Result<Vec<_>>>()?;
    super::mux::publish_output(destination, cancel, |out| {
        out.write_all(b"RIFF")?;
        out.write_all(&riff.to_le_bytes())?;
        out.write_all(b"WAVEfmt ")?;
        out.write_all(&40u32.to_le_bytes())?;
        for value in [0xfffeu16, channels as u16] {
            out.write_all(&value.to_le_bytes())?;
        }
        for value in [fmt.rate, bytes_per_second] {
            out.write_all(&value.to_le_bytes())?;
        }
        for value in [
            alignment,
            u16::from(fmt.sample.bits()),
            22,
            u16::from(fmt.valid_bits),
        ] {
            out.write_all(&value.to_le_bytes())?;
        }
        out.write_all(&layout.mask().to_le_bytes())?;
        let codec = if sample.floating() { 3u32 } else { 1 };
        out.write_all(&codec.to_le_bytes())?;
        out.write_all(&[0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113])?;
        if sample.floating() {
            out.write_all(b"fact")?;
            out.write_all(&4u32.to_le_bytes())?;
            out.write_all(&(spec.frames as u32).to_le_bytes())?;
        }
        out.write_all(b"data")?;
        out.write_all(&data32.to_le_bytes())?;
        let frames = 4096;
        let mut plane = vec![0; frames * width];
        let mut interleaved = vec![0; frames * usize::from(alignment)];
        let mut left = spec.frames;
        while left > 0 {
            cancel.check()?;
            let count = left.min(frames as u64) as usize;
            for (channel, file) in files.iter_mut().enumerate() {
                file.read_exact(&mut plane[..count * width])?;
                for (line, value) in interleaved
                    .chunks_exact_mut(usize::from(alignment))
                    .zip(plane[..count * width].chunks_exact(width))
                {
                    line[channel * width..(channel + 1) * width].copy_from_slice(value);
                }
            }
            out.write_all(&interleaved[..count * usize::from(alignment)])?;
            left -= count as u64;
        }
        if data % 2 != 0 {
            out.write_all(&[0])?;
        }
        Ok(total)
    })
}
