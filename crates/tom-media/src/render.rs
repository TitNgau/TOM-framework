//! Finite, bounded composition. Configuration is independent of the execution.
use crate::{
    AudioBlocks, BLOCK, Cancel, Error, Ffmpeg, Format, MAX_FRAME_BYTES, Member, Provider, Result,
    process::{Scratch, capture, publish},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufWriter, Write},
    ops::Range,
    path::Path,
};
use tom_core::{Span, Time};

pub struct AudioUse<'a> {
    pub provider: &'a dyn Provider,
    pub member: Member,
    pub source: Span,
    pub target: Span,
    pub gain_milli: i32,
}
pub struct VisualUse<'a> {
    pub provider: &'a dyn Provider,
    pub member: Member,
    pub source: Span,
    pub target: Span,
    pub x: u32,
    pub y: u32,
}
pub struct Composition<'a> {
    pub end: Time,
    pub rate: u32,
    pub frames_per_second: u32,
    pub width: u32,
    pub height: u32,
    pub audio: Vec<AudioUse<'a>>,
    pub visual: Vec<VisualUse<'a>>,
}
/// Straight RGBA8 in sRGB code values, indexed on the output frame grid.
pub struct RgbaOverlay<'a> {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub frames: &'a BTreeMap<u64, Vec<u8>>,
}
#[derive(serde::Serialize, Debug)]
pub struct Receipt {
    pub samples: u64,
    pub frames: u64,
}

struct Active<'a> {
    out: Range<u64>,
    data: Box<dyn AudioBlocks + 'a>,
    gain: i32,
}

fn mapping(source: Span, target: Span, end: Time) -> Result<()> {
    if source.start() < Time::ZERO
        || target.start() < Time::ZERO
        || source.is_empty()
        || target.end() > end
        || source.length()? != target.length()?
    {
        return Err(Error::Invalid("clip extent".into()));
    }
    Ok(())
}

pub fn render(
    tools: &Ffmpeg,
    c: &Composition<'_>,
    output: &Path,
    cancel: &Cancel,
) -> Result<Receipt> {
    render_with_overlays(tools, c, &[], output, cancel)
}

pub fn render_with_overlays(
    tools: &Ffmpeg,
    c: &Composition<'_>,
    overlays: &[RgbaOverlay<'_>],
    output: &Path,
    cancel: &Cancel,
) -> Result<Receipt> {
    cancel.check()?;
    if !(8000..=192000).contains(&c.rate)
        || !(1..=120).contains(&c.frames_per_second)
        || c.audio.len() > 8
        || c.visual.len() > 8
        || overlays.len() > 8
        || c.end <= Time::ZERO
    {
        return Err(Error::Limit);
    }
    let samples = c.end.ceil_sample(c.rate)?;
    let frames = c.end.ceil_sample(c.frames_per_second)?;
    let pixels = (u64::from(c.width) * u64::from(c.height)).min(u64::MAX / 3);
    let frame_bytes = pixels * 3;
    if frame_bytes == 0
        || frame_bytes > MAX_FRAME_BYTES as u64
        || u128::from(frame_bytes) * u128::from(frames) + 2 * u128::from(samples)
            > 1024 * 1024 * 1024
    {
        return Err(Error::Limit);
    }
    for overlay in overlays {
        let bytes = u64::from(overlay.width) * u64::from(overlay.height);
        if bytes == 0
            || u64::from(overlay.x) + u64::from(overlay.width) > u64::from(c.width)
            || u64::from(overlay.y) + u64::from(overlay.height) > u64::from(c.height)
            || overlay
                .frames
                .iter()
                .any(|(index, rgba)| *index >= frames || rgba.len() as u64 != bytes * 4)
        {
            return Err(Error::Invalid("RGBA overlay extent".into()));
        }
    }
    let scratch = Scratch::new()?;
    let pcm = scratch.path("audio.pcm");
    let rgb = scratch.path("video.rgb");
    let staged = scratch.path("output.mkv");
    let mut audio = BufWriter::new(File::create(&pcm)?);
    let mut tracks = Vec::new();
    for track in &c.audio {
        mapping(track.source, track.target, c.end)?;
        if !(-8000..=8000).contains(&track.gain_milli) {
            return Err(Error::Limit);
        }
        let input = track.source.absolute_samples(c.rate)?;
        let out = track.target.absolute_samples(c.rate)?;
        let (n, d) = track
            .target
            .start()
            .checked_sub(track.source.start())?
            .parts();
        if (i128::from(n) * i128::from(c.rate)) % i128::from(d) != 0
            || input.len_u64() != out.len_u64()
        {
            return Err(Error::Unsupported("nonaligned clip resampling phase"));
        }
        tracks.push(Active {
            out,
            data: track.provider.audio(track.member, input, c.rate, cancel)?,
            gain: track.gain_milli,
        });
    }
    let mut buffer = [0i16; BLOCK];
    let mut accum = [0i64; BLOCK];
    for position in (0..samples).step_by(BLOCK) {
        cancel.check()?;
        let count = (samples - position).min(BLOCK as u64) as usize;
        accum[..count].fill(0);
        for item in &mut tracks {
            let lo = position.max(item.out.start);
            let hi = (position + count as u64).min(item.out.end);
            if hi > lo {
                let len = (hi - lo) as usize;
                let mut filled = 0;
                while filled < len {
                    let n = item.data.read(&mut buffer[filled..len])?;
                    if n == 0 || n > len - filled {
                        return Err(Error::Backend);
                    }
                    filled += n;
                }
                for (dst, sample) in accum[(lo - position) as usize..][..len]
                    .iter_mut()
                    .zip(&buffer[..len])
                {
                    *dst += i64::from(*sample) * i64::from(item.gain);
                }
            }
        }
        for value in &accum[..count] {
            let sample = (*value / 1000).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            audio.write_all(&sample.to_le_bytes())?;
        }
    }
    audio.flush()?;
    drop(audio);
    drop(tracks);
    let mut video = BufWriter::new(File::create(&rgb)?);
    let mut canvas = vec![0; frame_bytes as usize];
    let mut layers = Vec::new();
    for layer in &c.visual {
        mapping(layer.source, layer.target, c.end)?;
        let Format::Visual(f) = layer.provider.identity(layer.member, cancel)?.format else {
            return Err(Error::Unsupported("visual composition input"));
        };
        if u64::from(layer.x) + u64::from(f.width) > u64::from(c.width)
            || u64::from(layer.y) + u64::from(f.height) > u64::from(c.height)
            || f.boundaries
                .last()
                .is_none_or(|&end| layer.source.end() > end)
        {
            return Err(Error::Invalid("visual layer extent".into()));
        }
        layers.push((layer, f));
    }
    for frame in 0..frames {
        cancel.check()?;
        canvas.fill(0);
        let t = Time::new(frame as i64, i64::from(c.frames_per_second))?;
        for (layer, f) in &layers {
            if !layer.target.contains(t) {
                continue;
            }
            let local = layer
                .source
                .start()
                .checked_add(t.checked_sub(layer.target.start())?)?;
            let frame = layer.provider.frame(layer.member, local, cancel)?;
            if frame.rgb.len() != f.bytes()? || !frame.interval.contains(local) {
                return Err(Error::Backend);
            }
            for (row, pixels) in frame.rgb.chunks_exact(f.width as usize * 3).enumerate() {
                let pos = ((row + layer.y as usize) * c.width as usize + layer.x as usize) * 3;
                canvas[pos..pos + pixels.len()].copy_from_slice(pixels);
            }
        }
        for overlay in overlays {
            if let Some(rgba) = overlay.frames.get(&frame) {
                for (row, pixels) in rgba.chunks_exact(overlay.width as usize * 4).enumerate() {
                    let pos =
                        ((row + overlay.y as usize) * c.width as usize + overlay.x as usize) * 3;
                    let source = pixels.as_chunks::<4>().0;
                    let target = canvas[pos..pos + overlay.width as usize * 3]
                        .as_chunks_mut::<3>()
                        .0;
                    for (src, dst) in source.iter().zip(target) {
                        let alpha = u16::from(src[3]);
                        for (s, d) in src.iter().zip(dst) {
                            *d = ((u16::from(*s) * alpha + u16::from(*d) * (255 - alpha) + 127)
                                / 255) as u8;
                        }
                    }
                }
            }
        }
        video.write_all(&canvas)?;
    }
    video.flush()?;
    drop(video);
    let mut cmd = tools.decoder();
    cmd.args([
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgb24",
        "-video_size",
        &format!("{}x{}", c.width, c.height),
        "-framerate",
        &c.frames_per_second.to_string(),
        "-i",
    ])
    .arg(rgb)
    .args(["-f", "s16le", "-ar", &c.rate.to_string(), "-ac", "1", "-i"])
    .arg(pcm)
    .args([
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "ffv1",
        "-threads",
        "1",
        "-c:a",
        "pcm_s16le",
        "-f",
        "matroska",
        "-n",
    ])
    .arg(&staged);
    capture(&mut cmd, 1024, cancel)?;
    publish(&staged, output, cancel)?;
    Ok(Receipt { samples, frames })
}

trait RangeLength {
    fn len_u64(&self) -> u64;
}
impl RangeLength for Range<u64> {
    fn len_u64(&self) -> u64 {
        self.end - self.start
    }
}
