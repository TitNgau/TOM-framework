use crate::{Cancel, Error, Member, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    process::Command,
};
use tom_core::{
    ObjectRef, Time,
    media::{AudioFormat, AudioSignal, MediaStream, SampleFormat, SourceEvidence},
    original::{OriginalMedia, OriginalSignal, VisualExtent},
};

use super::process::{ROW_BYTES, scan};

const FORMATS: &str = "mov,matroska,wav,flac,mp3,png_pipe,jpeg_pipe";
const METADATA_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OriginalRequest {
    pub member: Member,
    /// Require a decoded display index, including for supported packet-indexed profiles.
    #[serde(default)]
    pub decode_index: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FramePoint {
    pub pts: i64,
    pub anchor: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameIndex {
    pub time_base: Time,
    pub end: i64,
    pub points: Vec<FramePoint>,
    pub evidence: FrameIndexEvidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameIndexEvidence {
    Still,
    FixedGridAccessUnits,
    Decoded,
}

impl FrameIndex {
    pub fn validate(&self) -> Result<()> {
        if self.points.is_empty()
            || self.time_base <= Time::ZERO
            || self.points.windows(2).any(|w| w[0].pts >= w[1].pts)
            || self.points.iter().any(|point| point.anchor > point.pts)
            || self.evidence != FrameIndexEvidence::Still
                && self.end <= self.points.last().unwrap().pts
            || self.evidence == FrameIndexEvidence::Still && self.points.len() != 1
        {
            return Err(Error::Invalid("display index".into()));
        }
        Ok(())
    }

    pub fn elapsed(&self, pts: i64) -> Result<Time> {
        ticks(
            pts.checked_sub(self.points[0].pts).ok_or(Error::Limit)?,
            self.time_base,
        )
    }

    /// Find the half-open display interval by an exact elapsed time.
    pub fn at(&self, elapsed: Time) -> Result<u64> {
        if elapsed < Time::ZERO
            || self.evidence != FrameIndexEvidence::Still && elapsed >= self.elapsed(self.end)?
            || self.evidence == FrameIndexEvidence::Still && elapsed != Time::ZERO
        {
            return Err(Error::Invalid("outside display extent".into()));
        }
        let position = self
            .points
            .partition_point(|point| self.elapsed(point.pts).is_ok_and(|time| time <= elapsed));
        position
            .checked_sub(1)
            .map(|n| n as u64)
            .ok_or(Error::Backend)
    }
}

pub struct IndexedSource {
    pub object: OriginalMedia,
    pub index: Vec<u8>,
}

/// An adapter describes one authorized, pinned input. Registration and host policy remain with the SDK.
pub trait OriginalProvider: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn inspect(
        &self,
        file: &File,
        key: ObjectRef,
        request: OriginalRequest,
        index_bytes: u64,
        max_source_bytes: u64,
        cancel: &Cancel,
    ) -> Result<IndexedSource>;
}

#[derive(Clone, Debug)]
pub struct FfmpegOriginal {
    ffprobe: PathBuf,
    version: String,
}

impl FfmpegOriginal {
    pub fn new(ffprobe: impl Into<PathBuf>, version: impl Into<String>) -> Self {
        Self {
            ffprobe: ffprobe.into(),
            version: version.into(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.ffprobe);
        cmd.args([
            "-v",
            "error",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            FORMATS,
        ]);
        cmd
    }
}

#[derive(Deserialize)]
struct Metadata {
    program_version: ProgramVersion,
    format: Format,
    streams: Vec<Stream>,
}
#[derive(Deserialize)]
struct ProgramVersion {
    version: String,
}
#[derive(Deserialize)]
struct Format {
    format_name: String,
}
#[derive(Deserialize)]
struct Rotation {
    rotation: Option<i32>,
}
#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_name: String,
    codec_type: String,
    time_base: Option<String>,
    start_pts: Option<i64>,
    duration_ts: Option<i64>,
    avg_frame_rate: Option<String>,
    has_b_frames: Option<u32>,
    nb_frames: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    color_space: Option<String>,
    color_range: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    channel_layout: Option<String>,
    bits_per_raw_sample: Option<String>,
    #[serde(default)]
    side_data_list: Vec<Rotation>,
}

fn get_time_base(value: Option<&str>) -> Result<Time> {
    let (num, den) = value
        .and_then(|text| text.split_once('/'))
        .ok_or(Error::Backend)?;
    let time = Time::new(
        num.parse().map_err(|_| Error::Backend)?,
        den.parse().map_err(|_| Error::Backend)?,
    )?;
    if time <= Time::ZERO {
        Err(Error::Backend)
    } else {
        Ok(time)
    }
}

fn ticks(tick: i64, base: Time) -> Result<Time> {
    let (num, den) = base.parts();
    Ok(Time::new(num.checked_mul(tick).ok_or(Error::Limit)?, den)?)
}

fn reset(file: &File) -> Result<()> {
    (&*file).seek(SeekFrom::Start(0))?;
    Ok(())
}

pub fn source_digest(file: &File, max: u64, cancel: &Cancel) -> Result<([u8; 32], u64)> {
    reset(file)?;
    let length = file.metadata()?.len();
    if length == 0 || length > max {
        return Err(Error::Limit);
    }
    let mut buffer = vec![0; 256 * 1024];
    let mut hash = Sha256::new();
    let mut read = 0u64;
    loop {
        cancel.check()?;
        let got = (&*file).read(&mut buffer)?;
        if got == 0 {
            break;
        }
        read = read.checked_add(got as u64).ok_or(Error::Limit)?;
        if read > length {
            return Err(Error::Replaced);
        }
        hash.update(&buffer[..got]);
    }
    if length != read {
        return Err(Error::Replaced);
    }
    reset(file)?;
    Ok((hash.finalize().into(), length))
}

impl OriginalProvider for FfmpegOriginal {
    fn id(&self) -> &str {
        "tom.ffmpeg.original"
    }

    fn inspect(
        &self,
        file: &File,
        key: ObjectRef,
        request: OriginalRequest,
        index_bytes: u64,
        max_source_bytes: u64,
        cancel: &Cancel,
    ) -> Result<IndexedSource> {
        let (container_sha256, source_bytes) = source_digest(file, max_source_bytes, cancel)?;
        let mut cmd = self.command();
        cmd.args([
            "-select_streams", &request.member.stream.to_string(), "-show_streams", "-show_format", "-show_program_version",
            "-show_entries",
            "program_version=version:format=format_name:stream=index,codec_name,codec_type,time_base,start_pts,duration_ts,avg_frame_rate,has_b_frames,nb_frames,width,height,pix_fmt,color_primaries,color_transfer,color_space,color_range,sample_rate,channels,channel_layout,bits_per_raw_sample:stream_side_data=rotation",
            "-of", "json=compact=1",
        ]);
        let mut bytes = Vec::new();
        scan(cmd, file, cancel, ROW_BYTES, |line| {
            if bytes.len() + line.len() > METADATA_BYTES {
                return Err(Error::Limit);
            }
            bytes.extend_from_slice(line);
            Ok(())
        })?;
        let metadata: Metadata = serde_json::from_slice(&bytes).map_err(|_| Error::Backend)?;
        let [stream] = metadata.streams.as_slice() else {
            return Err(Error::Backend);
        };
        if stream.index != request.member.stream {
            return Err(Error::Backend);
        }
        let base = get_time_base(stream.time_base.as_deref())?;
        let start = stream.start_pts.unwrap_or(0);
        let mut origin = ticks(start, base)?;
        let channel = request.member.channel;
        let mut index = Vec::new();
        let (signal, rule) = match stream.codec_type.as_str() {
            "video" if channel.is_none() => {
                let (width, height) = stream.width.zip(stream.height).ok_or(Error::Backend)?;
                let still = matches!(
                    metadata.format.format_name.as_str(),
                    "png_pipe" | "jpeg_pipe"
                );
                let frame_index = if still {
                    FrameIndex {
                        time_base: base,
                        end: 0,
                        points: vec![FramePoint { pts: 0, anchor: 0 }],
                        evidence: FrameIndexEvidence::Still,
                    }
                } else {
                    self.video_index(
                        file,
                        stream,
                        base,
                        request.decode_index,
                        index_bytes,
                        cancel,
                    )?
                };
                origin = ticks(frame_index.points[0].pts, base)?;
                let duration = if still {
                    None
                } else {
                    Some(frame_index.elapsed(frame_index.end)?)
                };
                index = serde_json::to_vec(&frame_index).map_err(|_| Error::Backend)?;
                if index.len() as u64 > index_bytes {
                    return Err(Error::Limit);
                }
                let color = VisualExtent {
                    width,
                    height,
                    frames: frame_index.points.len() as u64,
                    duration,
                    constant_rate: detect_rate(&frame_index)?,
                    pixel_format: stream.pix_fmt.clone().ok_or(Error::Backend)?,
                    color_primaries: stream.color_primaries.clone(),
                    color_transfer: stream.color_transfer.clone(),
                    color_space: stream.color_space.clone(),
                    color_range: stream.color_range.clone(),
                    rotation: stream
                        .side_data_list
                        .iter()
                        .find_map(|side| side.rotation)
                        .unwrap_or(0),
                    index_sha256: Sha256::digest(&index).into(),
                };
                (
                    OriginalSignal::Visual(Box::new(color)),
                    "source display timestamps",
                )
            }
            "audio"
                if channel
                    .zip(stream.channels)
                    .is_some_and(|(selected, count)| selected < count) =>
            {
                let rate = stream
                    .sample_rate
                    .as_deref()
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or(Error::Backend)?;
                let sample = match stream.codec_name.as_str() {
                    "pcm_s16le" => SampleFormat::S16Le,
                    "pcm_s24le" => SampleFormat::S24Le,
                    "pcm_s32le" => SampleFormat::S32Le,
                    "pcm_f32le" => SampleFormat::F32Le,
                    "pcm_f64le" => SampleFormat::F64Le,
                    "flac" => match stream.bits_per_raw_sample.as_deref() {
                        Some("16") => SampleFormat::S16Le,
                        Some("24") => SampleFormat::S24Le,
                        Some("32") => SampleFormat::S32Le,
                        _ => return Err(Error::Unsupported("FLAC depth")),
                    },
                    "aac" | "mp3" => SampleFormat::F32Le,
                    _ => return Err(Error::Unsupported("original audio codec")),
                };
                let frames = if matches!(stream.codec_name.as_str(), "aac" | "mp3")
                    || stream.duration_ts.is_none()
                {
                    self.audio_frames(file, stream, cancel)?
                } else {
                    ticks(stream.duration_ts.unwrap(), base)?.ceil_sample(rate)?
                };
                let valid_bits = stream
                    .bits_per_raw_sample
                    .as_deref()
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0 && n <= sample.bits() && !sample.floating())
                    .unwrap_or(sample.bits());
                (
                    OriginalSignal::Audio(AudioSignal {
                        format: AudioFormat {
                            sample,
                            valid_bits,
                            rate,
                        },
                        frames,
                    }),
                    "source member samples after decoder priming",
                )
            }
            _ => return Err(Error::Unsupported("original stream member")),
        };
        let evidence = SourceEvidence {
            provider: self.id().into(),
            implementation: format!("{}/{}", self.version, metadata.program_version.version),
            container: metadata.format.format_name,
            container_sha256,
            stream: MediaStream {
                stream: stream.index,
                codec: stream.codec_name.clone(),
                source_start: Some(origin),
                time_base: Some(base),
                channel_count: stream.channels,
                channel_layout: stream.channel_layout.clone(),
            },
            channel,
            role: None,
            interpretation: rule.into(),
        };
        Ok(IndexedSource {
            object: OriginalMedia {
                key,
                source_bytes,
                evidence,
                signal,
            },
            index,
        })
    }
}

impl FfmpegOriginal {
    fn audio_frames(&self, file: &File, stream: &Stream, cancel: &Cancel) -> Result<u64> {
        reset(file)?;
        let mut command = self.command();
        command.args([
            "-select_streams",
            &stream.index.to_string(),
            "-show_frames",
            "-show_entries",
            "frame=nb_samples",
            "-of",
            "compact=p=0",
        ]);
        let mut total = 0u64;
        scan(command, file, cancel, ROW_BYTES, |line| {
            if let Some(n) = number(line, "nb_samples") {
                total = total
                    .checked_add(u64::try_from(n).map_err(|_| Error::Backend)?)
                    .ok_or(Error::Limit)?;
            }
            Ok(())
        })?;
        if total == 0 {
            Err(Error::Backend)
        } else {
            Ok(total)
        }
    }

    fn video_index(
        &self,
        file: &File,
        stream: &Stream,
        base: Time,
        decoded: bool,
        budget: u64,
        cancel: &Cancel,
    ) -> Result<FrameIndex> {
        // Admit a fast index only when the demuxer reports one access unit per packet
        // and the observed grid, count, duration and origin all corroborate that profile.
        let eligible = !decoded
            && matches!(stream.codec_name.as_str(), "h264" | "hevc" | "prores")
            && stream.has_b_frames == Some(0)
            && stream.nb_frames.is_some()
            && stream.start_pts == Some(0);
        if eligible {
            let attempted = self.index_scan(file, stream, base, false, budget, cancel)?;
            let rate = get_time_base(stream.avg_frame_rate.as_deref()).ok();
            if detect_rate(&attempted)? == rate
                && rate.is_some()
                && stream.nb_frames.as_deref().and_then(|s| s.parse().ok())
                    == Some(attempted.points.len())
                && stream.duration_ts == Some(attempted.end)
            {
                return Ok(attempted);
            }
        }
        self.index_scan(file, stream, base, true, budget, cancel)
    }

    fn index_scan(
        &self,
        file: &File,
        stream: &Stream,
        base: Time,
        decoded: bool,
        budget: u64,
        cancel: &Cancel,
    ) -> Result<FrameIndex> {
        reset(file)?;
        let mut cmd = self.command();
        let (operation, fields) = if decoded {
            (
                "-show_frames",
                "frame=best_effort_timestamp,pts,duration,key_frame,width,height",
            )
        } else {
            ("-show_packets", "packet=pts,dts,duration,flags")
        };
        cmd.args([
            "-select_streams",
            &stream.index.to_string(),
            operation,
            "-show_entries",
            fields,
            "-of",
            "compact=p=0",
        ]);
        let mut points = Vec::new();
        let mut anchor = None;
        let mut end = 0;
        scan(cmd, file, cancel, ROW_BYTES, |row| {
            let Some(pts) = number(row, "pts") else {
                if row.iter().all(|b| b.is_ascii_whitespace()) {
                    return Ok(());
                }
                return Err(Error::Unsupported("unverified presentation timestamp"));
            };
            if decoded
                && (number(row, "best_effort_timestamp") != Some(pts)
                    || number(row, "width") != stream.width.map(i64::from)
                    || number(row, "height") != stream.height.map(i64::from))
            {
                return Err(Error::Unsupported(
                    "ambiguous timestamp or variable dimensions",
                ));
            }
            if value(row, "flags").is_some_and(|flags| flags.contains(&b'D')) {
                return Ok(());
            }
            if number(row, "key_frame") == Some(1)
                || value(row, "flags").is_some_and(|flags| flags.contains(&b'K'))
            {
                anchor = Some(pts);
            }
            let Some(candidate) = anchor else {
                return Err(Error::Unsupported("missing decoder entry point"));
            };
            let duration = number(row, "duration").filter(|d| *d > 0);
            end = duration.and_then(|d| pts.checked_add(d)).unwrap_or(pts);
            if ((points.len() as u64 + 1) * 48 + 1024) > budget {
                return Err(Error::Limit);
            }
            points.push(FramePoint {
                pts,
                anchor: candidate,
            });
            Ok(())
        })?;
        let index = FrameIndex {
            time_base: base,
            end,
            points,
            evidence: if decoded {
                FrameIndexEvidence::Decoded
            } else {
                FrameIndexEvidence::FixedGridAccessUnits
            },
        };
        index.validate()?;
        Ok(index)
    }
}

fn value<'a>(row: &'a [u8], name: &str) -> Option<&'a [u8]> {
    row.trim_ascii()
        .split(|&b| b == b'|')
        .find_map(|field| field.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
}

fn number(row: &[u8], name: &str) -> Option<i64> {
    std::str::from_utf8(value(row, name)?).ok()?.parse().ok()
}

fn detect_rate(index: &FrameIndex) -> Result<Option<Time>> {
    if index.evidence == FrameIndexEvidence::Still {
        return Ok(None);
    }
    let Some(pair) = index.points.first_chunk::<2>() else {
        return Ok(None);
    };
    let step = pair[1].pts.checked_sub(pair[0].pts).ok_or(Error::Limit)?;
    if index
        .points
        .windows(2)
        .all(|p| p[1].pts.checked_sub(p[0].pts) == Some(step))
        && index.end.checked_sub(index.points.last().unwrap().pts) == Some(step)
    {
        let (num, den) = ticks(step, index.time_base)?.parts();
        return Ok(Some(Time::new(den, num)?));
    }
    Ok(None)
}
