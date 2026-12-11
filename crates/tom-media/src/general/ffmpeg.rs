use super::*;
use crate::{
    Error,
    process::{Pipe, capture},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::PathBuf,
    process::Command,
};
use tom_core::{Time, media::MediaStream};

const DEMUXERS: &str = "mov,wav,flac,mp3,matroska,png_pipe,jpeg_pipe";
const MAX_PROBE: usize = 8 * 1024 * 1024;
const MAX_FRAMES: usize = 18_000;
const MAX_FRAME_BYTES: u64 = 1920 * 1080 * 4;

#[derive(Clone, Debug)]
pub struct FfmpegProvider {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

impl Default for FfmpegProvider {
    fn default() -> Self {
        Self::new("ffmpeg", "ffprobe")
    }
}

impl FfmpegProvider {
    pub fn new(ffmpeg: impl Into<PathBuf>, ffprobe: impl Into<PathBuf>) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
        }
    }
}

#[derive(Deserialize)]
struct Probe {
    format: Container,
    streams: Vec<RawStream>,
}
#[derive(Deserialize)]
struct Container {
    format_name: String,
}
#[derive(Deserialize)]
struct Rotation {
    rotation: Option<i32>,
    side_data_type: Option<String>,
}
#[derive(Deserialize)]
struct RawStream {
    index: u32,
    codec_type: String,
    codec_name: String,
    channels: Option<u32>,
    channel_layout: Option<String>,
    sample_rate: Option<String>,
    bits_per_raw_sample: Option<String>,
    time_base: Option<String>,
    start_pts: Option<i64>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    color_space: Option<String>,
    color_range: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    #[serde(default)]
    side_data_list: Vec<Rotation>,
}

fn ratio(text: &str) -> Result<Time> {
    let (a, b) = text
        .split_once('/')
        .ok_or_else(|| Error::Invalid("time base".into()))?;
    Ok(Time::new(
        a.parse()
            .map_err(|_| Error::Invalid("time numerator".into()))?,
        b.parse()
            .map_err(|_| Error::Invalid("time denominator".into()))?,
    )?)
}

fn ticks(value: i64, time_base: Time) -> Result<Time> {
    let (n, d) = time_base.parts();
    Ok(Time::new(value.checked_mul(n).ok_or(Error::Limit)?, d)?)
}

impl RawStream {
    fn public(&self) -> Result<MediaStream> {
        let time_base = self.time_base.as_deref().map(ratio).transpose()?;
        Ok(MediaStream {
            stream: self.index,
            codec: self.codec_name.clone(),
            source_start: self
                .start_pts
                .zip(time_base)
                .map(|(pts, base)| ticks(pts, base))
                .transpose()?,
            time_base,
            channel_count: self.channels,
            channel_layout: self.channel_layout.clone(),
        })
    }
}

struct Bound {
    provider: FfmpegProvider,
    file: PathBuf,
    info: SourceInfo,
    raw: Vec<RawStream>,
    bytes: u64,
    version: String,
}

fn decode_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| Error::Invalid(e.to_string()))
}

impl MediaProvider for FfmpegProvider {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "ffmpeg-native".into(),
            interpretation_version: "1".into(),
            containers: [
                "wav",
                "flac",
                "mp3",
                "mov/mp4/m4a",
                "matroska",
                "png",
                "jpeg",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            audio: vec![
                SampleFormat::S16Le,
                SampleFormat::S24Le,
                SampleFormat::S32Le,
                SampleFormat::F32Le,
            ],
            formats: vec![PixelFormat::Rgba8],
            native_seek: false,
        }
    }

    fn bind(
        &self,
        source: &Path,
        scratch: &Path,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Box<dyn FiniteSource>> {
        let file = scratch.join("source");
        let mut input = File::open(source)?;
        if !input.metadata()?.is_file() {
            return Err(Error::Unsupported("non-regular input"));
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)?;
        let mut sha = Sha256::new();
        let mut bytes = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            cancel.check()?;
            let count = input.read(&mut buf)?;
            if count == 0 {
                break;
            }
            bytes += count as u64;
            if bytes > max_bytes {
                return Err(Error::Limit);
            }
            output.write_all(&buf[..count])?;
            sha.update(&buf[..count]);
        }
        drop(output);
        let mut cmd = Command::new(&self.ffprobe);
        cmd.args([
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
        .arg(&file);
        let probe: Probe = decode_json(&capture(&mut cmd, MAX_PROBE, cancel)?)?;
        if probe.streams.len() > 64 {
            return Err(Error::Limit);
        }
        let mut v = Command::new(&self.ffmpeg);
        v.arg("-version");
        let display = capture(&mut v, 16_384, cancel)?;
        let version = String::from_utf8_lossy(&display)
            .lines()
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        if version.is_empty() {
            return Err(Error::Backend);
        }
        Ok(Box::new(Bound {
            provider: self.clone(),
            file,
            info: SourceInfo {
                container: probe.format.format_name,
                sha256: sha.finalize().into(),
                streams: probe
                    .streams
                    .iter()
                    .map(RawStream::public)
                    .collect::<Result<_>>()?,
            },
            raw: probe.streams,
            bytes,
            version,
        }))
    }
}

impl FiniteSource for Bound {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    fn scratch_bytes(&self) -> u64 {
        self.bytes
    }

    fn decode(
        &self,
        request: DecodeRequest,
        out: &mut dyn Write,
        cancel: &Cancel,
    ) -> Result<(Signal, SourceEvidence)> {
        let stream = self
            .raw
            .iter()
            .find(|s| s.index == request.member.stream)
            .ok_or_else(|| Error::Invalid("stream index".into()))?;
        let (signal, role, origin, rule) = match stream.codec_type.as_str() {
            "audio" => self.decode_audio(stream, request.member.channel, out, cancel)?,
            "video" if request.member.channel.is_none() => {
                self.decode_visual(stream, request.assume_sdr, out, cancel)?
            }
            _ => return Err(Error::Unsupported("stream type or channel selection")),
        };
        let mut stream = stream.public()?;
        if origin.is_some() {
            stream.source_start = origin;
        }
        let evidence = SourceEvidence {
            provider: "ffmpeg-native".into(),
            implementation: self.version.clone(),
            container: self.info.container.clone(),
            container_sha256: self.info.sha256,
            stream,
            channel: request.member.channel,
            role,
            interpretation: rule,
        };
        Ok((signal, evidence))
    }
}

type Decoded = (Signal, Option<String>, Option<Time>, String);

impl Bound {
    fn decoder(&self) -> Command {
        let mut cmd = Command::new(&self.provider.ffmpeg);
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-noautorotate",
            "-format_whitelist",
            DEMUXERS,
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&self.file);
        cmd
    }

    fn decode_audio(
        &self,
        stream: &RawStream,
        channel: Option<u32>,
        out: &mut dyn Write,
        cancel: &Cancel,
    ) -> Result<Decoded> {
        let channels = stream.channels.ok_or(Error::Unsupported("channel count"))?;
        let channel = channel
            .filter(|&c| c < channels)
            .ok_or(Error::Unsupported("select one channel explicitly"))?;
        let rate: u32 = stream
            .sample_rate
            .as_deref()
            .and_then(|v| v.parse().ok())
            .filter(|&rate| rate > 0)
            .ok_or(Error::Unsupported("sample rate"))?;
        let source_bits = stream
            .bits_per_raw_sample
            .as_deref()
            .and_then(|v| v.parse::<u8>().ok());
        let (sample, codec, format, exact) = match stream.codec_name.as_str() {
            "pcm_s16le" => (SampleFormat::S16Le, "pcm_s16le", "s16le", true),
            "pcm_s24le" => (SampleFormat::S24Le, "pcm_s24le", "s24le", true),
            "pcm_s32le" => (SampleFormat::S32Le, "pcm_s32le", "s32le", true),
            "pcm_f32le" => (SampleFormat::F32Le, "pcm_f32le", "f32le", true),
            "flac" => match source_bits {
                Some(16) => (SampleFormat::S16Le, "pcm_s16le", "s16le", true),
                Some(24) => (SampleFormat::S24Le, "pcm_s24le", "s24le", true),
                Some(32) => (SampleFormat::S32Le, "pcm_s32le", "s32le", true),
                _ => return Err(Error::Unsupported("FLAC bit depth")),
            },
            "mp3" | "aac" => (SampleFormat::F32Le, "pcm_f32le", "f32le", false),
            _ => return Err(Error::Unsupported("native audio codec")),
        };
        let mut cmd = self.decoder();
        cmd.args([
            "-map",
            &format!("0:{}", stream.index),
            "-vn",
            "-sn",
            "-dn",
            "-af",
            &format!("pan=mono|c0=c{channel}"),
            "-c:a",
            codec,
            "-f",
            format,
            "pipe:1",
        ]);
        let mut pipe = Pipe::spawn(&mut cmd)?;
        let mut buffer = [0u8; 12_288];
        let mut frames = 0;
        loop {
            let count = pipe.fill(&mut buffer, cancel)?;
            if count == 0 {
                break;
            }
            if count % sample.bytes() != 0 {
                return Err(Error::Backend);
            }
            out.write_all(&buffer[..count])?;
            frames += (count / sample.bytes()) as u64;
        }
        let role = channel_role(stream.channel_layout.as_deref(), channel, channels);
        let rule = if exact {
            "native width; FFmpeg presentation and channel selection"
        } else {
            "FFmpeg post-priming float decode; channel selection, no resampling"
        };
        Ok((
            Signal::Audio(AudioSignal {
                format: AudioFormat {
                    sample,
                    valid_bits: source_bits
                        .filter(|&n| exact && n > 0 && n <= sample.bits())
                        .unwrap_or(sample.bits()),
                    rate,
                },
                frames,
            }),
            role,
            None,
            rule.into(),
        ))
    }

    fn decode_visual(
        &self,
        stream: &RawStream,
        assumed: bool,
        out: &mut dyn Write,
        cancel: &Cancel,
    ) -> Result<Decoded> {
        let still = matches!(stream.codec_name.as_str(), "png" | "mjpeg")
            && matches!(self.info.container.as_str(), "png_pipe" | "jpeg_pipe");
        if !still && stream.codec_name != "h264" {
            return Err(Error::Unsupported("reference video codec"));
        }
        if stream.side_data_list.iter().any(|s| {
            s.side_data_type.as_deref().is_some_and(|name| {
                name.contains("ICC") || name.contains("Mastering") || name.contains("Content light")
            })
        }) {
            return Err(Error::Unsupported("visual color side data"));
        }
        let rotation = stream
            .side_data_list
            .iter()
            .find_map(|s| s.rotation)
            .map(|degrees| (-i64::from(degrees)).rem_euclid(360) as u16)
            .unwrap_or(0);
        let pixel = stream
            .pix_fmt
            .as_deref()
            .ok_or(Error::Unsupported("pixel layout"))?;
        let rgb = matches!(pixel, "rgb24" | "rgba" | "rgb0" | "gray" | "ya8" | "pal8");
        let yuv = matches!(
            pixel,
            "yuv420p" | "yuv422p" | "yuv444p" | "yuvj420p" | "yuvj422p" | "yuvj444p"
        );
        if !(rgb || yuv) {
            return Err(Error::Unsupported("reference SDR 8-bit pixel layout"));
        }
        let known = |v: Option<&str>| !matches!(v, None | Some("unknown" | "unspecified"));
        let p = stream.color_primaries.as_deref();
        let t = stream.color_transfer.as_deref();
        let m = stream.color_space.as_deref();
        let range = stream.color_range.as_deref();
        let implicit_range = pixel.starts_with("yuvj");
        if (yuv && !implicit_range && !known(range) && !assumed)
            || (known(range) && !matches!(range, Some("pc" | "tv" | "jpeg" | "mpeg")))
            || (known(p) && p != Some("bt709"))
            || (known(t) && !matches!(t, Some("bt709" | "iec61966-2-1")))
            || (known(m) && !matches!(m, Some("bt709" | "gbr" | "bt470bg" | "smpte170m")))
            || ((!known(t) || !known(p) || (yuv && !known(m))) && !assumed)
        {
            return Err(Error::Unsupported(
                "color metadata requires supported SDR or an explicit interpretation",
            ));
        }
        let (grid, origin) = if still {
            (Vec::new(), None)
        } else {
            self.frame_grid(stream, cancel)?
        };
        let black = if matches!(stream.color_range.as_deref(), Some("pc" | "jpeg"))
            || pixel.starts_with("yuvj")
        {
            "pc"
        } else {
            "tv"
        };
        let matrix = if matches!(m, Some("bt470bg" | "smpte170m")) || (still && yuv && !known(m)) {
            "bt601"
        } else {
            "bt709"
        };
        let color = Color {
            primaries: Some("bt709".into()),
            transfer: Some(
                t.filter(|_| known(t))
                    .unwrap_or(if still { "iec61966-2-1" } else { "bt709" })
                    .into(),
            ),
            matrix: Some("gbr".into()),
            range: Some("pc".into()),
            alpha: if rgb && matches!(pixel, "rgba" | "ya8" | "pal8") {
                Alpha::Straight
            } else {
                Alpha::Opaque
            },
            interpretation: Some(format!(
                "SDR RGB8, source matrix {}, source range {}; explicit default={assumed}",
                if rgb { "gbr" } else { matrix },
                if rgb { "pc" } else { black }
            )),
        };
        let format = VisualSignal {
            width: stream.width.ok_or(Error::Unsupported("image width"))?,
            height: stream.height.ok_or(Error::Unsupported("image height"))?,
            pixels: PixelFormat::Rgba8,
            color,
            rotation,
            boundaries: grid,
        };
        if format.frame_bytes()? > MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        let mut cmd = self.decoder();
        cmd.args([
            "-map",
            &format!("0:{}", stream.index),
            "-an",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
        ]);
        if yuv {
            cmd.args([
                "-vf",
                &format!(
                    "scale=in_color_matrix={matrix}:in_range={black}:out_range=pc,format=rgba"
                ),
            ]);
        }
        cmd.args([
            "-pix_fmt",
            "rgba",
            "-c:v",
            "rawvideo",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
        let mut pipe = Pipe::spawn(&mut cmd)?;
        let mut block = [0; 64 * 1024];
        let mut total = 0u64;
        let expected = format.byte_len()?;
        loop {
            let len = pipe.read(&mut block, cancel)?;
            if len == 0 {
                break;
            }
            total += len as u64;
            if total > expected {
                return Err(Error::Backend);
            }
            out.write_all(&block[..len])?;
        }
        if total != expected {
            return Err(Error::Backend);
        }
        Ok((Signal::Visual(format), None, origin,
            "FFmpeg presentation order and edit list; elapsed from first decoded PTS; no frame-rate conversion".into()))
    }

    fn frame_grid(&self, stream: &RawStream, cancel: &Cancel) -> Result<(Vec<Time>, Option<Time>)> {
        #[derive(Deserialize)]
        struct Frame {
            pts: Option<i64>,
            best_effort_timestamp: Option<i64>,
            width: u32,
            height: u32,
            duration: Option<i64>,
            pkt_duration: Option<i64>,
        }
        #[derive(Deserialize)]
        struct Frames {
            frames: Vec<Frame>,
        }
        let mut cmd = Command::new(&self.provider.ffprobe);
        cmd.args([
            "-v",
            "error",
            "-select_streams",
            &stream.index.to_string(),
            "-show_frames",
            "-show_entries",
            "frame=pts,best_effort_timestamp,duration,pkt_duration,width,height",
            "-of",
            "json",
            "-format_whitelist",
            DEMUXERS,
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&self.file);
        let Frames { frames } = decode_json(&capture(&mut cmd, MAX_PROBE, cancel)?)?;
        if frames.len() > MAX_FRAMES {
            return Err(Error::Limit);
        }
        if frames.iter().any(|frame| {
            frame.pts.is_none()
                || frame.pts != frame.best_effort_timestamp
                || Some(frame.width) != stream.width
                || Some(frame.height) != stream.height
        }) {
            return Err(Error::Unsupported(
                "missing actual PTS or changing coded dimensions",
            ));
        }
        let first = frames
            .first()
            .and_then(|f| f.best_effort_timestamp)
            .ok_or(Error::Backend)?;
        let last = frames.last().ok_or(Error::Backend)?;
        let end = last
            .best_effort_timestamp
            .zip(last.duration.or(last.pkt_duration).filter(|&n| n > 0))
            .and_then(|(pts, n)| pts.checked_add(n))
            .ok_or(Error::Unsupported("final frame duration"))?;
        let base = ratio(stream.time_base.as_deref().ok_or(Error::Backend)?)?;
        let grid = frames
            .iter()
            .map(|f| f.best_effort_timestamp)
            .chain([Some(end)])
            .map(|pts| {
                ticks(
                    pts.and_then(|n| n.checked_sub(first))
                        .ok_or(Error::Backend)?,
                    base,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        if grid.windows(2).any(|w| w[0] >= w[1]) {
            return Err(Error::Unsupported("non-increasing presentation timestamps"));
        }
        Ok((grid, Some(ticks(first, base)?)))
    }
}

fn channel_role(layout: Option<&str>, index: u32, channels: u32) -> Option<String> {
    let roles: &[&str] = match (layout, channels) {
        (_, 1) => &["mono"],
        (Some("stereo"), 2) => &["front-left", "front-right"],
        (Some("quad"), 4) => &["front-left", "front-right", "back-left", "back-right"],
        (Some("5.1"), 6) => &[
            "front-left",
            "front-right",
            "front-center",
            "lfe",
            "back-left",
            "back-right",
        ],
        (Some("5.1(side)"), 6) => &[
            "front-left",
            "front-right",
            "front-center",
            "lfe",
            "side-left",
            "side-right",
        ],
        _ => &[],
    };
    roles.get(index as usize).map(|role| (*role).into())
}
