use crate::{
    Audio, AudioBlocks, BLOCK, Cancel, Error, Format, Frame, Identity, Member, Provider, Result,
    Visual,
    process::{Pipe, Scratch, capture},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};
use tom_core::{Span, Time};

const CONTAINER_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const DEMUXERS: &str = "mov,wav,flac,png_pipe,matroska";
const PROBE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_VIDEO_FRAMES: usize = 18_000;

#[derive(Clone)]
pub struct Ffmpeg {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    pixel_alpha: Arc<Mutex<Option<BTreeMap<String, bool>>>>,
}

impl Default for Ffmpeg {
    fn default() -> Self {
        Self::new("ffmpeg", "ffprobe")
    }
}
impl Ffmpeg {
    pub fn new(ffmpeg: impl Into<PathBuf>, ffprobe: impl Into<PathBuf>) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
            pixel_alpha: Arc::default(),
        }
    }

    fn has_alpha(&self, format: &str, cancel: &Cancel) -> Result<bool> {
        let mut formats = self.pixel_alpha.lock().map_err(|_| Error::Backend)?;
        if formats.is_none() {
            #[derive(Deserialize)]
            struct FormatFlags {
                alpha: u8,
            }
            #[derive(Deserialize)]
            struct PixelFormat {
                name: String,
                flags: FormatFlags,
            }
            #[derive(Deserialize)]
            struct PixelFormats {
                pixel_formats: Vec<PixelFormat>,
            }
            let mut cmd = Command::new(&self.ffprobe);
            cmd.args(["-v", "error", "-show_pixel_formats", "-of", "json"]);
            let data: PixelFormats = json(&capture(&mut cmd, PROBE_LIMIT, cancel)?)?;
            *formats = Some(
                data.pixel_formats
                    .into_iter()
                    .map(|entry| (entry.name, entry.flags.alpha != 0))
                    .collect(),
            );
        }
        formats
            .as_ref()
            .and_then(|formats| formats.get(format))
            .copied()
            .ok_or(Error::Unsupported("unknown visual pixel format"))
    }

    pub(crate) fn decoder(&self) -> Command {
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-threads",
            "1",
            "-filter_threads",
            "1",
        ]);
        cmd
    }

    /// Bind a private immutable working copy; rebind with an expected container digest to detect replacement.
    pub fn bind(
        &self,
        source: &Path,
        expected: Option<&str>,
        cancel: &Cancel,
    ) -> Result<BoundFile> {
        cancel.check()?;
        if !source.metadata()?.is_file() {
            return Err(Error::Unsupported("non-regular input"));
        }
        let mut input = File::open(source)?;
        let scratch = Scratch::new()?;
        let path = scratch.path("input");
        let mut out = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let mut total = 0u64;
        let mut hash = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            cancel.check()?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > CONTAINER_LIMIT {
                return Err(Error::Limit);
            }
            hash.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
        }
        drop(out);
        let digest = format!("{:x}", hash.finalize());
        if expected.is_some_and(|value| value != digest) {
            return Err(Error::Replaced);
        }
        let mut command = Command::new(&self.ffprobe);
        command
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-of",
                "json",
                "-format_whitelist",
                DEMUXERS,
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&path);
        let probe: Probe = json(&capture(&mut command, PROBE_LIMIT, cancel)?)?;
        if !matches!(
            probe.format.format_name.as_str(),
            "mov,mp4,m4a,3gp,3g2,mj2" | "wav" | "flac" | "png_pipe" | "image2" | "matroska,webm"
        ) {
            return Err(Error::Unsupported("container format"));
        }
        Ok(BoundFile {
            tools: self.clone(),
            path,
            _scratch: scratch,
            digest,
            streams: probe.streams,
            identities: Mutex::new(BTreeMap::new()),
        })
    }
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Container,
}
#[derive(Deserialize)]
struct Container {
    format_name: String,
}
#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: String,
    codec_name: String,
    sample_rate: Option<String>,
    channels: Option<u32>,
    start_pts: Option<i64>,
    width: Option<u32>,
    height: Option<u32>,
    has_b_frames: Option<u32>,
    time_base: Option<String>,
    avg_frame_rate: Option<String>,
    pix_fmt: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

pub struct BoundFile {
    tools: Ffmpeg,
    path: PathBuf,
    _scratch: Scratch,
    digest: String,
    streams: Vec<Stream>,
    identities: Mutex<BTreeMap<(u32, Option<u32>), Identity>>,
}

fn json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| Error::Invalid(e.to_string()))
}
fn ratio(s: Option<&str>) -> Result<(i64, i64)> {
    let (a, b) = s
        .and_then(|s| s.split_once('/'))
        .ok_or(Error::Unsupported("time base"))?;
    let parse = |v: &str| {
        v.parse::<i64>()
            .map_err(|_| Error::Unsupported("time base"))
    };
    let (a, b) = (parse(a)?, parse(b)?);
    if a <= 0 || b <= 0 {
        return Err(Error::Unsupported("time base"));
    }
    Ok((a, b))
}
fn integer(s: Option<&str>) -> Result<u32> {
    s.and_then(|s| s.parse().ok())
        .filter(|&n| (8000..=192000).contains(&n))
        .ok_or(Error::Unsupported("sample rate"))
}
fn tick(i: i64, n: i64, d: i64) -> Result<Time> {
    Ok(Time::new(i.checked_mul(n).ok_or(Error::Limit)?, d)?)
}

impl BoundFile {
    /// Open a continuous source from this verified private mono WAVE copy.
    pub fn into_continuous_wave(
        self,
        member: Member,
        cancel: &Cancel,
    ) -> Result<crate::continuous::BoundWave> {
        use crate::continuous::{BoundWave, Format as ContinuousFormat, Source, WaveSource};
        let Format::Audio(audio) = self.identity(member, cancel)?.format else {
            return Err(Error::Unsupported("continuous Audio bound WAVE"));
        };
        if member.stream != 0 || member.channel != Some(0) {
            return Err(Error::Unsupported("continuous mono WAVE member 0"));
        }
        let source = WaveSource::open(&self.path)
            .map_err(|_| Error::Unsupported("continuous bound WAVE"))?;
        if source.format()
            != (ContinuousFormat::Audio {
                rate: audio.rate,
                channels: 1,
            })
            || source.remaining() != audio.samples
        {
            return Err(Error::Invalid(
                "continuous WAVE differs from bound member".into(),
            ));
        }
        Ok(BoundWave::from_binding(source, self))
    }
    pub fn container_sha256(&self) -> &str {
        &self.digest
    }
    pub fn members(&self) -> Vec<Member> {
        self.streams
            .iter()
            .flat_map(|s| match s.codec_type.as_str() {
                "audio" if s.channels.is_some_and(|n| (1..=2).contains(&n)) => {
                    (0..s.channels.unwrap())
                        .map(|channel| Member {
                            stream: s.index,
                            channel: Some(channel),
                        })
                        .collect()
                }
                "video" => vec![Member {
                    stream: s.index,
                    channel: None,
                }],
                _ => Vec::new(),
            })
            .collect()
    }

    fn stream(&self, member: Member) -> Result<&Stream> {
        let s = self
            .streams
            .iter()
            .find(|s| s.index == member.stream)
            .ok_or(Error::Unsupported("stream"))?;
        if s.start_pts.unwrap_or(0) != 0 {
            return Err(Error::Unsupported("nonzero stream start"));
        }
        match (s.codec_type.as_str(), s.codec_name.as_str(), member.channel) {
            ("audio", "pcm_s16le" | "alac" | "flac", Some(c))
                if s.channels.is_some_and(|n| (1..=2).contains(&n) && c < n) =>
            {
                Ok(s)
            }
            ("video", "h264" | "png" | "ffv1", None) if s.has_b_frames.unwrap_or(0) == 0 => Ok(s),
            _ => Err(Error::Unsupported("member, codec or frame reordering")),
        }
    }

    fn command(&self, member: Member) -> Command {
        let mut cmd = self.tools.decoder();
        cmd.args([
            "-format_whitelist",
            DEMUXERS,
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&self.path)
        .args(["-map", &format!("0:{}", member.stream), "-threads", "1"]);
        cmd
    }

    fn audio_pipe(&self, member: Member, samples: Option<Range<u64>>, rate: u32) -> Result<Pipe> {
        let s = self.stream(member)?;
        let native = integer(s.sample_rate.as_deref())?;
        let channel = member.channel.ok_or(Error::Unsupported("audio member"))?;
        let mut filters = format!("pan=mono|c0=c{channel}");
        if native != rate {
            filters.push_str(&format!(",aresample={rate}"));
        }
        if let Some(r) = samples {
            filters.push_str(&format!(
                ",atrim=start_sample={}:end_sample={}",
                r.start, r.end
            ));
        }
        Pipe::spawn(self.command(member).args([
            "-vn",
            "-af",
            &filters,
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "pipe:1",
        ]))
    }

    fn visual(&self, member: Member, cancel: &Cancel) -> Result<Visual> {
        let s = self.stream(member)?;
        let width = s.width.ok_or(Error::Unsupported("width"))?;
        let height = s.height.ok_or(Error::Unsupported("height"))?;
        let boundaries = if s.codec_name == "png" {
            vec![Time::ZERO, Time::new(1, 1)?]
        } else {
            let (tb_n, tb_d) = ratio(s.time_base.as_deref())?;
            let (fps_n, fps_d) = ratio(s.avg_frame_rate.as_deref())?;
            if fps_n > 120 * fps_d {
                return Err(Error::Limit);
            }
            let mut cmd = Command::new(&self.tools.ffprobe);
            cmd.args([
                "-v",
                "error",
                "-select_streams",
                &member.stream.to_string(),
                "-show_frames",
                "-show_entries",
                "frame=best_effort_timestamp,pix_fmt",
                "-of",
                "json",
                "-format_whitelist",
                DEMUXERS,
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&self.path);
            #[derive(Deserialize)]
            struct Frames {
                frames: Vec<Timestamp>,
            }
            #[derive(Deserialize)]
            struct Timestamp {
                best_effort_timestamp: i64,
                pix_fmt: Option<String>,
            }
            let frames: Frames = json(&capture(&mut cmd, PROBE_LIMIT, cancel)?)?;
            if frames.frames.is_empty() || frames.frames.len() > MAX_VIDEO_FRAMES {
                return Err(Error::Limit);
            }
            let mut pts = Vec::with_capacity(frames.frames.len() + 1);
            for (index, frame) in frames.frames.iter().enumerate() {
                let actual = tick(frame.best_effort_timestamp, tb_n, tb_d)?;
                if actual != tick(index as i64, fps_d, fps_n)? {
                    return Err(Error::Unsupported("variable or quantized input PTS"));
                }
                if frame.pix_fmt != s.pix_fmt {
                    return Err(Error::Unsupported("variable visual pixel format"));
                }
                pts.push(actual);
            }
            pts.push(tick(pts.len() as i64, fps_d, fps_n)?);
            pts
        };
        let v = Visual {
            width,
            height,
            boundaries,
        };
        v.bytes()?;
        Ok(v)
    }

    /// Recover the actual packed pixels only from the explicitly interpreted finite carrier.
    pub fn linear_rgba25(&self, member: Member, cancel: &Cancel) -> Result<(Visual, Vec<u8>)> {
        let stream = self.stream(member)?;
        let has = |name: &str, value: &str| {
            stream
                .tags
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case(name) && v == value)
        };
        if stream.codec_name != "ffv1"
            || stream.pix_fmt.as_deref() != Some("bgra")
            || !has("TOM_COLOR", "linear")
            || !has("TOM_ALPHA", "premultiplied")
        {
            return Err(Error::Unsupported("RGBA color or alpha interpretation"));
        }
        let actual = self.visual(member, cancel)?;
        if actual.boundaries.len() != 26
            || actual
                .boundaries
                .iter()
                .enumerate()
                .any(|(i, t)| Time::new(i as i64, 25).ok().as_ref() != Some(t))
        {
            return Err(Error::Unsupported("RGBA frame grid"));
        }
        let size = 100u64 * u64::from(actual.width) * u64::from(actual.height);
        if size > 64 * 1024 * 1024 {
            return Err(Error::Limit);
        }
        let bytes = capture(
            self.command(member).args([
                "-fps_mode",
                "passthrough",
                "-an",
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "pipe:1",
            ]),
            size as usize,
            cancel,
        )?;
        if bytes.len() != size as usize
            || bytes
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3].iter().any(|v| *v > p[3]))
        {
            return Err(Error::Invalid("RGBA output extent or alpha".into()));
        }
        Ok((actual, bytes))
    }

    fn video_pipe(&self, member: Member, index: Option<usize>, pixels: &str) -> Result<Pipe> {
        let mut cmd = self.command(member);
        if let Some(n) = index {
            cmd.args(["-vf", &format!("select=eq(n\\,{n})"), "-frames:v", "1"]);
        }
        Pipe::spawn(cmd.args([
            "-fps_mode",
            "passthrough",
            "-an",
            "-pix_fmt",
            pixels,
            "-f",
            "rawvideo",
            "pipe:1",
        ]))
    }
}

impl BoundFile {
    /// True only for a still image recognized by the actual media probe.
    pub fn is_static_visual(&self, member: Member) -> Result<bool> {
        let stream = self.stream(member)?;
        Ok(stream.codec_name == "png")
    }
}

impl Provider for BoundFile {
    fn identity(&self, member: Member, cancel: &Cancel) -> Result<Identity> {
        cancel.check()?;
        let key = (member.stream, member.channel);
        if let Some(cached) = self
            .identities
            .lock()
            .map_err(|_| Error::Backend)?
            .get(&key)
        {
            return Ok(cached.clone());
        }
        let (domain, format, mut pipe) = if member.channel.is_some() {
            let rate = integer(self.stream(member)?.sample_rate.as_deref())?;
            (
                "sha256:pcm-s16le-mono",
                Format::Audio(Audio { rate, samples: 0 }),
                self.audio_pipe(member, None, rate)?,
            )
        } else {
            (
                "sha256:rgb24-pts-zero",
                Format::Visual(self.visual(member, cancel)?),
                self.video_pipe(member, None, "rgb24")?,
            )
        };
        let mut bytes = [0u8; 65536];
        let mut total = 0u64;
        let mut h = Sha256::new();
        loop {
            let n = pipe.read(&mut bytes, cancel)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > CONTAINER_LIMIT * 4 {
                return Err(Error::Limit);
            }
            h.update(&bytes[..n]);
        }
        let format = match format {
            Format::Audio(mut a) if total > 0 && total.is_multiple_of(2) => {
                a.samples = total / 2;
                Format::Audio(a)
            }
            Format::Visual(v) if total == v.bytes()? as u64 * (v.boundaries.len() - 1) as u64 => {
                Format::Visual(v)
            }
            _ => return Err(Error::Backend),
        };
        let id = Identity {
            domain: domain.into(),
            digest: format!("{:x}", h.finalize()),
            format,
        };
        self.identities
            .lock()
            .map_err(|_| Error::Backend)?
            .insert(key, id.clone());
        Ok(id)
    }

    fn audio(
        &self,
        member: Member,
        samples: Range<u64>,
        rate: u32,
        cancel: &Cancel,
    ) -> Result<Box<dyn AudioBlocks + '_>> {
        let Format::Audio(f) = self.identity(member, cancel)?.format else {
            return Err(Error::Unsupported("audio"));
        };
        if !(8000..=192000).contains(&rate)
            || samples.start > samples.end
            || u128::from(samples.end)
                > (u128::from(f.samples) * u128::from(rate)).div_ceil(u128::from(f.rate))
        {
            return Err(Error::Invalid("sample range or rate".into()));
        }
        let remaining = samples.end - samples.start;
        let pipe = if remaining == 0 {
            None
        } else {
            Some(self.audio_pipe(member, Some(samples), rate)?)
        };
        Ok(Box::new(PcmStream {
            pipe,
            remaining,
            cancel: cancel.clone(),
        }))
    }

    fn frame(&self, member: Member, time: Time, cancel: &Cancel) -> Result<Frame> {
        let Format::Visual(v) = self.identity(member, cancel)?.format else {
            return Err(Error::Unsupported("visual"));
        };
        let index = v.index(time)?;
        let format = self.stream(member)?.pix_fmt.as_deref().unwrap_or("");
        let alpha = self.tools.has_alpha(format, cancel)?;
        if alpha && !matches!(format, "rgba" | "bgra" | "argb" | "abgr" | "pal8" | "ya8") {
            return Err(Error::Unsupported("explicit alpha interpretation required"));
        }
        let mut pipe =
            self.video_pipe(member, Some(index), if alpha { "rgba" } else { "rgb24" })?;
        let mut rgb = vec![0; v.bytes()?];
        if alpha {
            // The RGB24 frame interface can represent only opaque pixels. Inspect
            // input alpha in bounded chunks before exposing any projected frame.
            let mut rgba = [0; 16 * 1024];
            for chunk in rgb.chunks_mut(12 * 1024) {
                let required = chunk.len() / 3 * 4;
                if pipe.fill(&mut rgba[..required], cancel)? != required {
                    return Err(Error::Backend);
                }
                for (dst, src) in chunk
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(rgba[..required].as_chunks::<4>().0)
                {
                    if src[3] != 255 {
                        return Err(Error::Unsupported("non-opaque alpha in RGB24 frame"));
                    }
                    dst.copy_from_slice(&src[..3]);
                }
            }
        } else if pipe.fill(&mut rgb, cancel)? != rgb.len() {
            return Err(Error::Backend);
        }
        if pipe.read(&mut [0], cancel)? != 0 {
            return Err(Error::Backend);
        }
        Ok(Frame {
            interval: Span::new(v.boundaries[index], v.boundaries[index + 1])?,
            rgb,
        })
    }
}

struct PcmStream {
    pipe: Option<Pipe>,
    remaining: u64,
    cancel: Cancel,
}
impl AudioBlocks for PcmStream {
    fn read(&mut self, dst: &mut [i16]) -> Result<usize> {
        self.cancel.check()?;
        let count = dst.len().min(BLOCK).min(self.remaining as usize);
        if count == 0 {
            return Ok(0);
        }
        let mut bytes = [0; BLOCK * 2];
        let pipe = self.pipe.as_mut().ok_or(Error::Backend)?;
        if pipe.fill(&mut bytes[..count * 2], &self.cancel)? != count * 2 {
            return Err(Error::Backend);
        }
        for (sample, word) in dst.iter_mut().zip(bytes[..count * 2].as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(*word);
        }
        self.remaining -= count as u64;
        if self.remaining == 0 {
            if pipe.read(&mut [0], &self.cancel)? != 0 {
                return Err(Error::Backend);
            }
            self.pipe = None;
        }
        Ok(count)
    }
}
