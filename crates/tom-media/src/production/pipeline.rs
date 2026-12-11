//! A reusable FFmpeg streaming sink and typed processing plans.
use super::process::{self, ROW_BYTES};
use crate::{Cancel, Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    sync::{Arc, atomic::AtomicU64},
};
use tom_core::{
    ContentRange, Time,
    original::{OriginalMedia, OriginalSignal},
};

pub struct Input {
    pub file: File,
    pub media: OriginalMedia,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewChoice {
    Original,
    Proxy,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GainPoint {
    /// Sample position in the processing rate, measured from the use start.
    pub sample: u64,
    pub value: f64,
    /// Keep this level until the next control point.
    #[serde(default)]
    pub hold: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AudioClip {
    pub input: usize,
    pub sample: u64,
    pub extent: u64,
    pub at: u64,
    pub gain: f64,
    #[serde(default)]
    pub envelope: Vec<GainPoint>,
    #[serde(default)]
    pub low_pass_hz: Option<u32>,
    /// Optional left and right contributions before the output stereo bus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<[f64; 2]>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AudioMix {
    pub rate: u32,
    pub frames: u64,
    pub clips: Vec<AudioClip>,
    /// Explicit left and right multipliers of the mixed mono bus.
    pub stereo: [f64; 2],
    #[serde(default)]
    pub aac_bitrate: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioEncoding {
    FloatWav,
    Mp3Abr { kbps: u32 },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelLayout {
    Selected,
    Stream,
    DownmixMono,
}

/// A single stream can bypass the multi-input mixer, preserving its source layout
/// or performing an explicit channel conversion in the output encoder chain.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AudioFile {
    pub input: usize,
    pub sample: u64,
    pub extent: u64,
    pub rate: u32,
    pub channels: ChannelLayout,
    pub encoding: AudioEncoding,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    Nearest,
    Bilinear,
    Bicubic,
    Lanczos,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264Videotoolbox,
    HevcVideotoolbox,
    H264Software,
    Ffv1,
    Prores,
}

impl Default for VideoCodec {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::H264Videotoolbox
        } else {
            Self::H264Software
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    Mp4,
    Mov,
    Matroska,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ColorBox {
    pub rect: Rect,
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VideoLayer {
    pub input: usize,
    pub source: Time,
    pub start_frame: u64,
    pub end_frame: u64,
    pub target: Rect,
    #[serde(default)]
    pub crop: Option<Rect>,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default)]
    pub rotation_degrees: f64,
    #[serde(default = "opaque")]
    pub opacity: f64,
    #[serde(default)]
    pub fade_in_frames: u64,
    #[serde(default)]
    pub fade_out_frames: u64,
    pub sampling: Sampling,
    #[serde(default)]
    pub paint: Option<ColorBox>,
}
fn opaque() -> f64 {
    1.0
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VideoAudio {
    /// A source binding to the container member, with all container channels retained.
    pub input: usize,
    pub source: Time,
    pub gain: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VideoTuning {
    pub aac_bitrate: u64,
    pub track_timescale: Option<u32>,
    pub group_of_pictures: Option<u32>,
    pub b_frames: Option<u8>,
    pub fast_start: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VideoPlan {
    pub width: u32,
    pub height: u32,
    pub rate: Time,
    pub frames: u64,
    pub layers: Vec<VideoLayer>,
    pub audio: Option<VideoAudio>,
    #[serde(default)]
    pub codec: VideoCodec,
    pub container: Container,
    pub bitrate: u64,
    #[serde(default)]
    pub hardware_decode: Option<bool>,
    #[serde(default)]
    pub tuning: Option<VideoTuning>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterUse {
    pub input: usize,
    pub range: Option<ContentRange>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterPlan {
    /// References inside the configuration address the declared uses in order.
    pub uses: Vec<AdapterUse>,
    pub configuration: serde_json::Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Program {
    Audio(AudioMix),
    AudioFile(AudioFile),
    Video(VideoPlan),
    Adapter(AdapterPlan),
}

#[derive(Default)]
pub struct Progress {
    frames: AtomicU64,
    micros: AtomicU64,
    bytes: AtomicU64,
}
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ProgressSnapshot {
    pub frames: u64,
    pub micros: u64,
    pub bytes: u64,
}

impl Progress {
    pub fn snapshot(&self) -> ProgressSnapshot {
        use std::sync::atomic::Ordering::Relaxed;
        ProgressSnapshot {
            frames: self.frames.load(Relaxed),
            micros: self.micros.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
        }
    }

    pub fn report(&self, snapshot: ProgressSnapshot) {
        use std::sync::atomic::Ordering::Relaxed;
        self.frames.store(snapshot.frames, Relaxed);
        self.micros.store(snapshot.micros, Relaxed);
        self.bytes.store(snapshot.bytes, Relaxed);
    }

    fn line(&self, raw: &[u8]) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let line = std::str::from_utf8(raw).map_err(|_| Error::Backend)?;
        if let Some((key, value)) = line.trim().split_once('=')
            && let Ok(value) = value.parse::<u64>()
        {
            match key {
                "frame" => self.frames.store(value, Relaxed),
                "out_time_us" => self.micros.store(value, Relaxed),
                "total_size" => self.bytes.store(value, Relaxed),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Output remains private until the caller accepts a complete worker result.
pub struct StagedOutput {
    directory: PathBuf,
    pub file: PathBuf,
    pub target: PathBuf,
    parent: PathBuf,
    directory_stamp: (u64, u64),
}

fn parent_identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let details = path.symlink_metadata()?;
    if !details.is_dir() {
        return Err(Error::Invalid("output parent".into()));
    }
    Ok((details.dev(), details.ino()))
}

impl StagedOutput {
    pub fn create(outputs: &Path, namespace: &str, target: PathBuf) -> Result<Self> {
        if !namespace.bytes().all(|byte| byte.is_ascii_hexdigit()) || namespace.len() != 32 {
            return Err(Error::Invalid("output namespace".into()));
        }
        let parent = target.parent().ok_or(Error::Backend)?.to_path_buf();
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::Backend)?;
        let directory_stamp = parent_identity(&parent)?;
        let directory = outputs.join(format!(
            ".tom-stream-{namespace}-{:032x}",
            u128::from_be_bytes(nonce)
        ));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        Ok(Self {
            file: directory.join("output"),
            directory,
            target,
            parent,
            directory_stamp,
        })
    }

    pub fn owns_stage_path(outputs: &Path, namespace: &str, path: &Path) -> bool {
        let prefix = format!(".tom-stream-{namespace}-");
        path.file_name().is_some_and(|name| name == "output")
            && path.parent().is_some_and(|directory| {
                directory.parent() == Some(outputs)
                    && directory
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| Self::is_stage_name(&prefix, name))
            })
    }

    fn is_stage_name(prefix: &str, name: &str) -> bool {
        name.strip_prefix(prefix).is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }

    pub fn recover(outputs: &Path, namespace: &str) -> Result<()> {
        let prefix = format!(".tom-stream-{namespace}-");
        for entry in fs::read_dir(outputs)? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| Self::is_stage_name(&prefix, name))
            {
                let directory = entry.path();
                match fs::remove_file(directory.join("output")) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                fs::remove_dir(directory)?;
            }
        }
        Ok(())
    }

    pub fn publish(&self, cancel: &Cancel) -> Result<u64> {
        cancel.check()?;
        if self.parent.canonicalize()? != self.parent
            || parent_identity(&self.parent)? != self.directory_stamp
        {
            return Err(Error::Replaced);
        }
        let size = self.file.metadata()?.len();
        match fs::hard_link(&self.file, &self.target) {
            Ok(()) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists && self.is_linked()? => {}
            Err(error) => return Err(error.into()),
        }
        File::open(&self.parent)
            .and_then(|dir| dir.sync_all())
            .map_err(Error::PublicationUncertain)?;
        Ok(size)
    }

    pub fn is_linked(&self) -> Result<bool> {
        use std::os::unix::fs::MetadataExt;
        let staging = self.file.symlink_metadata()?;
        match self.target.symlink_metadata() {
            Ok(target) => {
                Ok(target.is_file()
                    && (target.dev(), target.ino()) == (staging.dev(), staging.ino()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for StagedOutput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.directory);
    }
}

pub struct Execution<'a> {
    pub encoder: &'a Path,
    pub mp3_writer: Option<&'a Path>,
    pub output_bytes: u64,
    pub worker_bytes: u64,
    pub max_inputs: usize,
    pub cancel: &'a Cancel,
    pub progress: &'a Progress,
}

impl Execution<'_> {
    pub fn encode(
        &self,
        program: &Program,
        inputs: Vec<Input>,
        destination: &StagedOutput,
    ) -> Result<u64> {
        self.cancel.check()?;
        if self.output_bytes == 0 || inputs.is_empty() || inputs.len() > self.max_inputs {
            return Err(Error::Limit);
        }
        if let Program::AudioFile(audio) = program
            && let Some(writer) = self.mp3_writer
            && let AudioEncoding::Mp3Abr { kbps } = audio.encoding
            && matches!(audio.channels, ChannelLayout::DownmixMono)
            && inputs.get(audio.input).is_some_and(|input| {
                matches!(input.media.signal,
                OriginalSignal::Audio(source) if source.format.rate == audio.rate)
            })
        {
            self.encode_mp3(writer, audio, kbps, inputs, destination)?;
            return self.finalize(program, destination);
        }
        let mut command = Command::new(self.encoder);
        command.args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-nostats",
            "-stats_period",
            "0.25",
            "-progress",
            "pipe:1",
            "-nostdin",
            "-n",
            "-filter_threads",
            "4",
            "-filter_complex_threads",
            "4",
        ]);
        let media = inputs.iter().map(|input| &input.media).collect::<Vec<_>>();
        if let Program::Audio(mix) = program
            && super::pcm_mix::supported(mix, &inputs)
        {
            check_program(program, &media, self.worker_bytes)?;
            let mixer = super::pcm_mix::Mixer::prepare(mix, &inputs)?;
            let grant = tom_media_process::grant(
                &mut command,
                &[mixer.descriptor()?],
                Some(self.output_bytes),
            )?;
            open_audio_input(
                &mut command,
                grant.descriptors[0],
                "f32le",
                "stereo",
                mix.rate,
            );
            command.args(["-map", "0:a:0"]);
            audio_sink(&mut command, mix.aac_bitrate)?;
            command.arg(&destination.file);
            let child = command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?;
            drop(command);
            std::thread::scope(|scope| {
                let writer = scope.spawn(|| mixer.write(mix, self.cancel));
                process::watch_lines(child, ROW_BYTES, self.cancel, |row| self.progress.line(row))?;
                writer.join().map_err(|_| Error::Backend)?
            })?;
            return self.finalize(program, destination);
        }
        let mut files = inputs
            .iter()
            .map(|input| input.file.try_clone())
            .collect::<std::io::Result<Vec<_>>>()?;
        let curves = match program {
            Program::Audio(audio) => {
                super::envelope::Curve::prepare(audio, &mut files, self.max_inputs)?
            }
            _ => Vec::new(),
        };
        let grant = tom_media_process::grant(&mut command, &files, Some(self.output_bytes))?;
        let descriptors = &grant.descriptors;
        let envelope_fds = curves
            .iter()
            .zip(&descriptors[inputs.len()..])
            .map(|(curve, fd)| (curve.track, *fd))
            .collect::<Vec<_>>();
        match program {
            Program::Audio(audio) => {
                compile_audio(&mut command, audio, &media, descriptors, &envelope_fds)?
            }

            Program::AudioFile(audio) => {
                compile_audio_file(&mut command, audio, &media, descriptors, false)?
            }
            Program::Video(video) => compile_video(
                &mut command,
                video,
                &media,
                descriptors,
                self.worker_bytes,
                false,
                super::front_index::reservation(video, &inputs, self.output_bytes),
            )?,
            Program::Adapter(_) => return Err(Error::Unsupported("adapter-specific program")),
        }
        command.arg(&destination.file);
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        drop(command);
        drop(files);
        std::thread::scope(|scope| {
            let writers = curves
                .into_iter()
                .map(|curve| scope.spawn(|| curve.write(self.cancel)))
                .collect::<Vec<_>>();
            process::watch_lines(child, ROW_BYTES, self.cancel, |row| self.progress.line(row))?;
            for writer in writers {
                writer.join().map_err(|_| Error::Backend)??;
            }
            Ok::<_, Error>(())
        })?;
        self.finalize(program, destination)
    }

    fn encode_mp3(
        &self,
        writer: &Path,
        audio: &AudioFile,
        bitrate: u32,
        inputs: Vec<Input>,
        destination: &StagedOutput,
    ) -> Result<()> {
        let source = inputs.get(audio.input).ok_or(Error::Backend)?;
        let OriginalSignal::Audio(signal) = source.media.signal else {
            return Err(Error::Unsupported("expected Audio"));
        };
        let end = audio.sample.checked_add(audio.extent).ok_or(Error::Limit)?;
        if audio.extent == 0 || end > signal.frames {
            return Err(Error::Invalid("audio file extent".into()));
        }
        let mut file = source.file.try_clone()?;
        let packed = if source.media.evidence.container == "wav"
            && source.media.evidence.stream.codec == "pcm_s16le"
            && source.media.evidence.stream.channel_count == Some(2)
            && source
                .media
                .evidence
                .stream
                .source_start
                .unwrap_or(Time::ZERO)
                == Time::ZERO
        {
            crate::continuous::WaveSource::from_file(file.try_clone()?)
                .and_then(|wave| wave.pcm16_at(audio.sample, audio.rate, 2))
                .ok()
        } else {
            None
        };
        if let Some(pcm) = packed {
            self.run_mp3_encoder(
                writer,
                audio,
                bitrate,
                destination,
                "s16-stereo",
                Stdio::from(pcm),
            )?;
        } else {
            file.seek(SeekFrom::Start(0))?;
            let mut decode = Command::new(self.encoder);
            decode.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            let media = inputs.iter().map(|input| &input.media).collect::<Vec<_>>();
            let files = inputs
                .iter()
                .map(|input| input.file.try_clone())
                .collect::<std::io::Result<Vec<_>>>()?;
            let grant = tom_media_process::grant(&mut decode, &files, None)?;
            compile_audio_file(&mut decode, audio, &media, &grant.descriptors, true)?;
            let child = decode.stdout(Stdio::piped()).stdin(Stdio::null()).spawn()?;
            let mut producer = process::ChildGuard::new(child);
            let pcm = producer.child().stdout.take().ok_or(Error::Backend)?;
            self.run_mp3_encoder(
                writer,
                audio,
                bitrate,
                destination,
                "f32-mono",
                Stdio::from(pcm),
            )?;
            producer.wait(self.cancel)?;
        }
        self.progress.report(ProgressSnapshot {
            frames: 0,
            micros: audio.extent.saturating_mul(1_000_000) / u64::from(audio.rate),
            bytes: destination.file.metadata()?.len(),
        });
        Ok(())
    }

    fn run_mp3_encoder(
        &self,
        writer: &Path,
        audio: &AudioFile,
        bitrate: u32,
        destination: &StagedOutput,
        format: &str,
        input: Stdio,
    ) -> Result<()> {
        let mut encode = Command::new(writer);
        let _grant = tom_media_process::grant(&mut encode, &[], Some(self.output_bytes))?;
        let child = encode
            .args([
                &audio.rate.to_string(),
                &bitrate.to_string(),
                &audio.extent.to_string(),
                format,
            ])
            .arg(&destination.file)
            .stdin(input)
            .stdout(Stdio::null())
            .spawn()?;
        process::ChildGuard::new(child).wait(self.cancel)
    }

    fn finalize(&self, program: &Program, destination: &StagedOutput) -> Result<u64> {
        self.cancel.check()?;
        if let Program::Video(plan) = program
            && self.progress.snapshot().frames != plan.frames
        {
            return Err(Error::Invalid(
                "encoded frame extent differs from the program".into(),
            ));
        }
        let output = OpenOptions::new().read(true).open(&destination.file)?;
        let size = output.metadata()?.len();
        if size == 0 || size > self.output_bytes {
            return Err(Error::Limit);
        }
        Ok(size)
    }
}

fn number(value: f64) -> Result<String> {
    if !value.is_finite() || value.abs() > 1024.0 {
        return Err(Error::Invalid("invalid filter parameter".into()));
    }
    Ok(value.to_string())
}

pub(super) fn seconds(time: Time) -> Result<String> {
    let (numerator, denominator) = time.parts();
    let microseconds = i128::from(numerator) * 1_000_000;
    let rounded = (microseconds + i128::from(denominator) / 2) / i128::from(denominator);
    if rounded < 0 || rounded > i64::MAX as i128 {
        return Err(Error::Limit);
    }
    Ok(format!(
        "{}.{:06}",
        rounded / 1_000_000,
        rounded % 1_000_000
    ))
}

pub(super) fn open_input(
    command: &mut Command,
    fd: i32,
    seek: Time,
    hw: bool,
    single_thread: bool,
) -> Result<()> {
    if hw {
        command.args(["-hwaccel", "videotoolbox"]);
    }
    if single_thread {
        command.args(["-threads", "1", "-thread_queue_size", "16"]);
    }
    if seek != Time::ZERO {
        command.args(["-ss", &seconds(seek)?]);
    }
    command.args([
        "-protocol_whitelist",
        "fd",
        "-format_whitelist",
        "mov,matroska,wav,flac,mp3,png_pipe,jpeg_pipe",
        "-fd",
        &fd.to_string(),
        "-i",
        "fd:",
    ]);
    Ok(())
}

fn compile_audio(
    command: &mut Command,
    mix: &AudioMix,
    media: &[&OriginalMedia],
    fds: &[i32],
    envelopes: &[(usize, i32)],
) -> Result<()> {
    if mix.rate == 0 || mix.frames == 0 || mix.clips.is_empty() {
        return Err(Error::Invalid("empty sample grid".into()));
    }
    let mut graph = Vec::new();
    let mut labels = String::new();
    let per_clip_routes = mix.clips.iter().any(|clip| clip.route.is_some());
    for (ordinal, clip) in mix.clips.iter().enumerate() {
        let source = media
            .get(clip.input)
            .ok_or(Error::Invalid("audio binding".into()))?;
        let OriginalSignal::Audio(audio) = source.signal else {
            return Err(Error::Unsupported("expected Audio"));
        };
        let end = clip.sample.checked_add(clip.extent).ok_or(Error::Limit)?;
        if clip.extent == 0 || end > audio.frames || clip.at >= mix.frames {
            return Err(Error::Invalid("audio source extent".into()));
        }
        open_input(command, fds[clip.input], Time::ZERO, false, true)?;
        let member = source.evidence.stream.stream;
        let mut filters = Vec::new();
        if source.evidence.stream.channel_count != Some(1) {
            let channel = source.evidence.channel.ok_or(Error::Backend)?;
            filters.push(format!("pan=mono|c0=c{channel}"));
        }
        if clip.sample != 0 || end != audio.frames {
            filters.push(format!(
                "atrim=start_sample={}:end_sample={end}",
                clip.sample
            ));
            filters.push("asetpts=PTS-STARTPTS".into());
        }
        if audio.format.rate != mix.rate {
            filters.push(format!("aresample={}", mix.rate));
        }
        if let Some(hz) = clip.low_pass_hz {
            if hz == 0 || hz >= mix.rate / 2 {
                return Err(Error::Invalid("low-pass frequency".into()));
            }
            filters.push(format!("lowpass=f={hz}"));
        }
        let gain = number(clip.gain)?;
        let mut stream = format!("{ordinal}:{member}");
        if clip.envelope.is_empty() {
            filters.push(format!("volume={gain}"));
        } else {
            verify_envelope(&clip.envelope)?;
            if let Some(index) = envelopes.iter().position(|(track, _)| *track == ordinal) {
                filters.push("aformat=sample_fmts=dblp".into());
                let envelope_input = mix.clips.len() + index;
                graph.push(format!("[{stream}]{}[curved{ordinal}]", filters.join(",")));
                graph.push(format!(
                    "[curved{ordinal}][{envelope_input}:a:0]amultiply[gain{ordinal}]"
                ));
                stream = format!("gain{ordinal}");
                filters.clear();
            }
        }
        if per_clip_routes {
            let [left, right] = clip.route.unwrap_or([1.0, 1.0]);
            let (left, right) = (number(left)?, number(right)?);
            filters.push(format!("pan=stereo|c0={left}*c0|c1={right}*c0"));
        }
        filters.push(format!("adelay={}S:all=1", clip.at));
        filters.push(format!("atrim=end_sample={}", mix.frames));
        graph.push(format!("[{stream}]{}[a{ordinal}]", filters.join(",")));
        labels.push_str(&format!("[a{ordinal}]"));
    }
    for (_, fd) in envelopes {
        open_audio_input(command, *fd, "f64le", "mono", mix.rate);
    }
    let [left, right] = [number(mix.stereo[0])?, number(mix.stereo[1])?];
    let right_source = usize::from(per_clip_routes);
    graph.push(format!(
        "{labels}amix=inputs={}:duration=longest:normalize=0,pan=stereo|c0={left}*c0|c1={right}*c{right_source},apad=whole_len={},atrim=end_sample={}[out]",
        mix.clips.len(), mix.frames, mix.frames));
    command.args(["-filter_complex", &graph.join(";"), "-map", "[out]"]);
    audio_sink(command, mix.aac_bitrate)
}

fn open_audio_input(command: &mut Command, fd: i32, format: &str, channels: &str, rate: u32) {
    command.args([
        "-protocol_whitelist",
        "fd",
        "-f",
        format,
        "-ar",
        &rate.to_string(),
        "-ch_layout",
        channels,
        "-fd",
        &fd.to_string(),
        "-i",
        "fd:",
    ]);
}

fn audio_sink(command: &mut Command, aac_bitrate: Option<u64>) -> Result<()> {
    if let Some(bitrate) = aac_bitrate {
        if bitrate == 0 {
            return Err(Error::Invalid("AAC bitrate".into()));
        }
        command.args(["-c:a", "aac", "-b:a", &bitrate.to_string(), "-f", "ipod"]);
    } else {
        command.args(["-c:a", "pcm_f32le", "-rf64", "auto", "-f", "wav"]);
    }
    Ok(())
}

fn compile_audio_file(
    command: &mut Command,
    plan: &AudioFile,
    media: &[&OriginalMedia],
    fds: &[i32],
    pcm_pipe: bool,
) -> Result<()> {
    let source = media
        .get(plan.input)
        .ok_or(Error::Invalid("audio binding".into()))?;
    let OriginalSignal::Audio(audio) = source.signal else {
        return Err(Error::Unsupported("expected Audio"));
    };
    let end = plan.sample.checked_add(plan.extent).ok_or(Error::Limit)?;
    if end > audio.frames || plan.extent == 0 || plan.rate == 0 {
        return Err(Error::Invalid("audio file extent or output rate".into()));
    }
    command.args(["-filter_threads", "1", "-threads", "1"]);
    open_input(command, fds[plan.input], Time::ZERO, false, false)?;
    command.args([
        "-map",
        &format!("0:{}", source.evidence.stream.stream),
        "-vn",
    ]);
    let mut filters = Vec::new();
    if plan.sample != 0 || end != audio.frames {
        filters.push(format!(
            "atrim=start_sample={}:end_sample={end}",
            plan.sample
        ));
        filters.push("asetpts=PTS-STARTPTS".into());
    }
    match plan.channels {
        ChannelLayout::DownmixMono => {
            filters.push("aformat=sample_fmts=fltp:channel_layouts=mono".into())
        }
        ChannelLayout::Selected if source.evidence.stream.channel_count != Some(1) => {
            let channel = source.evidence.channel.ok_or(Error::Backend)?;
            filters.push(format!("pan=mono|c0=c{channel}"));
        }
        _ => {}
    }
    if !filters.is_empty() {
        command.args(["-af", &filters.join(",")]);
    }
    command.args(["-ar", &plan.rate.to_string()]);
    if pcm_pipe {
        command.args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"]);
        return Ok(());
    }
    match plan.encoding {
        AudioEncoding::FloatWav => {
            command.args(["-c:a", "pcm_f32le", "-rf64", "auto", "-f", "wav"])
        }
        AudioEncoding::Mp3Abr { kbps } if (8..=320).contains(&kbps) => command.args([
            "-c:a",
            "libmp3lame",
            "-abr",
            "1",
            "-b:a",
            &format!("{kbps}k"),
            "-f",
            "mp3",
        ]),
        AudioEncoding::Mp3Abr { .. } => return Err(Error::Invalid("MP3 target bitrate".into())),
    };
    Ok(())
}

fn verify_envelope(points: &[GainPoint]) -> Result<()> {
    if points[0].sample != 0
        || points
            .windows(2)
            .any(|pair| pair[0].sample >= pair[1].sample)
    {
        return Err(Error::Invalid(
            "ordered envelope points, starting at sample zero, required".into(),
        ));
    }
    for point in points {
        number(point.value)?;
    }
    Ok(())
}

pub fn check_program(
    program: &Program,
    sources: &[&OriginalMedia],
    workspace_bytes: u64,
) -> Result<()> {
    let mut command = Command::new("ffmpeg");
    let fds = vec![0; sources.len()];
    match program {
        Program::Audio(mix) => compile_audio(&mut command, mix, sources, &fds, &[]),
        Program::AudioFile(audio) => compile_audio_file(&mut command, audio, sources, &fds, false),
        Program::Video(plan) => compile_video(
            &mut command,
            plan,
            sources,
            &fds,
            workspace_bytes,
            false,
            None,
        ),
        Program::Adapter(_) => Err(Error::Unsupported("adapter-specific program")),
    }
}

pub fn frames_to_time(frames: u64, rate: Time) -> Result<Time> {
    let (rate_num, rate_den) = rate.parts();
    if rate_num <= 0 {
        return Err(Error::Invalid("output frame grid".into()));
    }
    Ok(Time::new(
        i64::try_from(frames)
            .map_err(|_| Error::Limit)?
            .checked_mul(rate_den)
            .ok_or(Error::Limit)?,
        rate_num,
    )?)
}

fn duration(plan: &VideoPlan) -> Result<Time> {
    let (rate_num, rate_den) = plan.rate.parts();
    if rate_num <= 0 || plan.frames == 0 {
        return Err(Error::Invalid("output frame grid".into()));
    }
    Ok(Time::new(
        i64::try_from(plan.frames)
            .map_err(|_| Error::Limit)?
            .checked_mul(rate_den)
            .ok_or(Error::Limit)?,
        rate_num,
    )?)
}

fn compile_video(
    command: &mut Command,
    plan: &VideoPlan,
    media: &[&OriginalMedia],
    fds: &[i32],
    worker_bytes: u64,
    preview: bool,
    front_index: Option<u32>,
) -> Result<()> {
    if plan.layers.is_empty() && !preview {
        return Err(Error::Invalid("missing visual layers".into()));
    }
    if plan.width == 0 || plan.height == 0 || plan.width % 2 != 0 || plan.height % 2 != 0 {
        return Err(Error::Invalid(
            "even output dimensions required by this encoder adapter".into(),
        ));
    }
    let work = u64::from(plan.width)
        .checked_mul(u64::from(plan.height))
        .and_then(|n| n.checked_mul(32))
        .ok_or(Error::Limit)?;
    let working_set = plan.layers.iter().try_fold(work, |bytes, layer| {
        let source = media
            .get(layer.input)
            .ok_or(Error::Invalid("visual binding".into()))?;
        let OriginalSignal::Visual(visual) = &source.signal else {
            return Err(Error::Unsupported("expected Visual"));
        };
        let source_pixels = u64::from(visual.width) * u64::from(visual.height);
        let target_pixels = u64::from(layer.target.width) * u64::from(layer.target.height);
        source_pixels
            .checked_mul(12)
            .and_then(|size| size.checked_add(bytes))
            .and_then(|size| {
                target_pixels
                    .checked_mul(4)
                    .and_then(|target| size.checked_add(target))
            })
            .ok_or(Error::Limit)
    })?;
    if working_set > worker_bytes {
        return Err(Error::Limit);
    }
    let (num, den) = plan.rate.parts();
    let runtime = duration(plan)?;
    let tuning = plan.tuning.unwrap_or(VideoTuning {
        aac_bitrate: 256_000,
        track_timescale: Some(90_000),
        group_of_pictures: Some(
            u32::try_from(
                num.checked_mul(2)
                    .ok_or(Error::Limit)?
                    .checked_div(den)
                    .ok_or(Error::Limit)?
                    .max(1),
            )
            .map_err(|_| Error::Limit)?,
        ),
        b_frames: Some(0),
        fast_start: false,
    });
    let full_base = plan.layers.first().is_some_and(|base| {
        base.start_frame == 0
            && base.end_frame == plan.frames
            && base.target
                == (Rect {
                    x: 0,
                    y: 0,
                    width: plan.width,
                    height: plan.height,
                })
            && base.rotation_degrees == 0.0
            && base.opacity == 1.0
            && base.fade_in_frames == 0
            && base.fade_out_frames == 0
    });
    let mut graph = Vec::new();
    let mut used = 0;
    let mut output = if full_base {
        String::new()
    } else {
        graph.push(format!(
            "color=c=black:s={}x{}:r={num}/{den}:d={}[base0]",
            plan.width,
            plan.height,
            seconds(runtime)?
        ));
        "base0".into()
    };
    for (layer_index, layer) in plan.layers.iter().enumerate() {
        let media = media
            .get(layer.input)
            .ok_or(Error::Invalid("visual binding".into()))?;
        let OriginalSignal::Visual(visual) = &media.signal else {
            return Err(Error::Unsupported("expected Visual"));
        };
        if layer.start_frame >= layer.end_frame
            || layer.end_frame > plan.frames
            || layer.source < Time::ZERO
            || layer.target.width == 0
            || layer.target.height == 0
            || !(0.0..=1.0).contains(&layer.opacity)
            || layer.fade_in_frames > layer.end_frame - layer.start_frame
            || layer.fade_out_frames > layer.end_frame - layer.start_frame
        {
            return Err(Error::Invalid("visual layer placement".into()));
        }
        let is_still = visual.duration.is_none();
        let span = Time::new(
            i64::try_from(layer.end_frame - layer.start_frame)
                .map_err(|_| Error::Limit)?
                .checked_mul(den)
                .ok_or(Error::Limit)?,
            num,
        )?;
        if visual.duration.is_some_and(|extent| {
            layer
                .source
                .checked_add(span)
                .map_or(true, |end| end > extent)
        }) || is_still && layer.source != Time::ZERO
        {
            return Err(Error::Invalid("visual source extent".into()));
        }
        open_input(
            command,
            fds[layer.input],
            layer.source,
            !is_still
                && plan.hardware_decode.unwrap_or({
                    cfg!(target_os = "macos")
                        && visual.width >= 2560
                        && matches!(media.evidence.stream.codec.as_str(), "h264" | "hevc")
                }),
            false,
        )?;
        let stream = media.evidence.stream.stream;
        let mut filters = Vec::new();
        let (mut width, mut height) = (visual.width, visual.height);
        if let Some(rect) = layer.crop {
            if rect.x < 0
                || rect.y < 0
                || rect.width == 0
                || rect.height == 0
                || i64::from(rect.x) + i64::from(rect.width) > i64::from(width)
                || i64::from(rect.y) + i64::from(rect.height) > i64::from(height)
            {
                return Err(Error::Invalid("crop outside image".into()));
            }
            filters.push(format!(
                "crop={}:{}:{}:{}",
                rect.width, rect.height, rect.x, rect.y
            ));
            (width, height) = (rect.width, rect.height);
        }
        if layer.flip_x {
            filters.push("hflip".into());
        }
        if layer.rotation_degrees != 0.0 {
            let angle = number(layer.rotation_degrees)?;
            filters.push("format=yuva420p".into());
            filters.push(format!(
                "rotate={angle}*PI/180:c=none:ow=rotw({angle}*PI/180):oh=roth({angle}*PI/180)"
            ));
            width = 0;
            height = 0;
        }
        if (width, height) != (layer.target.width, layer.target.height) {
            let scaling = match layer.sampling {
                Sampling::Nearest => "neighbor",
                Sampling::Bilinear => "bilinear",
                Sampling::Bicubic => "bicubic",
                Sampling::Lanczos => "lanczos",
            };
            filters.push(format!(
                "scale={}:{}:flags={scaling}",
                layer.target.width, layer.target.height
            ));
        }
        if layer.opacity != 1.0 || layer.fade_in_frames != 0 || layer.fade_out_frames != 0 {
            if layer.opacity != 1.0 {
                filters.push("format=rgba".into());
                filters.push(format!("colorchannelmixer=aa={}", number(layer.opacity)?));
            }
            filters.push("format=yuva420p".into());
        }
        if is_still && (layer.fade_in_frames != 0 || layer.fade_out_frames != 0) {
            filters.push("loop=loop=-1:size=1:start=0".into());
            filters.push(format!("settb={den}/{num}"));
            filters.push("setpts=N".into());
        }
        if visual.constant_rate != Some(plan.rate) && !is_still {
            filters.push(format!("fps={num}/{den}:round=up:eof_action=pass"));
        }
        if layer.fade_in_frames != 0 {
            filters.push(format!("fade=t=in:s=0:n={}:alpha=1", layer.fade_in_frames));
        }
        if layer.fade_out_frames != 0 {
            let start = layer.end_frame - layer.start_frame - layer.fade_out_frames;
            filters.push(format!(
                "fade=t=out:s={start}:n={}:alpha=1",
                layer.fade_out_frames
            ));
        }
        if let Some(paint) = layer.paint {
            let r = paint.rect;
            let color = format!(
                "0x{:02x}{:02x}{:02x}",
                paint.rgba[0], paint.rgba[1], paint.rgba[2]
            );
            filters.push(format!(
                "drawbox=x={}:y={}:w={}:h={}:color={color}@{}:t=fill",
                r.x,
                r.y,
                r.width,
                r.height,
                number(f64::from(paint.rgba[3]) / 255.0)?
            ));
        }
        if layer.start_frame != 0 {
            filters.push(format!(
                "setpts=PTS-STARTPTS+{}*{den}/{num}/TB",
                layer.start_frame
            ));
        }
        let raw = format!("{used}:{stream}");
        used += 1;
        let input = if filters.is_empty() {
            raw
        } else {
            let label = format!("layer{layer_index}");
            graph.push(format!("[{raw}]{}[{label}]", filters.join(",")));
            label
        };
        if layer_index == 0 && full_base {
            output = input;
        } else {
            let out = format!("canvas{layer_index}");
            let x = layer.target.x;
            let y = layer.target.y;
            if layer.start_frame == 0 && layer.end_frame == plan.frames && !is_still {
                graph.push(format!(
                    "[{output}][{input}]overlay=x={x}:y={y}:shortest=1[{out}]"
                ));
            } else {
                let start = layer.start_frame;
                let end = layer.end_frame;
                graph.push(format!("[{output}][{input}]overlay=x={x}:y={y}:eof_action={}:enable='gte(n,{start})*lt(n,{end})'[{out}]",
                    if is_still { "repeat" } else { "pass" }));
            }
            output = out;
        }
    }
    let audio = plan
        .audio
        .as_ref()
        .map(|audio| {
            let source = media
                .get(audio.input)
                .ok_or(Error::Invalid("audio binding".into()))?;
            let OriginalSignal::Audio(signal) = source.signal else {
                return Err(Error::Unsupported("expected Audio"));
            };
            let shared = plan.layers.iter().position(|layer| {
                layer.source == audio.source
                    && media[layer.input].evidence.container_sha256
                        == source.evidence.container_sha256
            });
            let input = if let Some(shared) = shared {
                shared
            } else {
                open_input(command, fds[audio.input], audio.source, false, false)?;
                used
            };
            let extent = runtime.ceil_sample(signal.format.rate)?;
            let gain = number(audio.gain)?;
            let filter = format!("atrim=end_sample={extent},asetpts=PTS-STARTPTS,volume={gain}");
            Ok((input, source.evidence.stream.stream, filter))
        })
        .transpose()?;
    if !graph.is_empty() {
        command.args(["-filter_complex", &graph.join(";")]);
    }
    let map = if output.contains(':') {
        output
    } else {
        format!("[{output}]")
    };
    command.args(["-map", &map]);
    if preview {
        if audio.is_some() {
            return Err(Error::Unsupported(
                "rendered preview expects a Visual-only plan",
            ));
        }
        command.args([
            "-t",
            &seconds(runtime)?,
            "-c:v",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-threads:v",
            "1",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
        return Ok(());
    }

    if let Some((input, channel, filter)) = audio {
        command.args(["-map", &format!("{input}:{channel}"), "-af", &filter]);
        if plan.container == Container::Matroska {
            command.args(["-c:a", "pcm_f32le"]);
        } else {
            command.args(["-c:a", "aac", "-b:a", &tuning.aac_bitrate.to_string()]);
        }
    }
    command.args(["-t", &seconds(runtime)?]);
    match plan.codec {
        VideoCodec::H264Videotoolbox | VideoCodec::HevcVideotoolbox => {
            let codec = if plan.codec == VideoCodec::H264Videotoolbox {
                "h264_videotoolbox"
            } else {
                "hevc_videotoolbox"
            };
            command.args([
                "-c:v",
                codec,
                "-allow_sw",
                "0",
                "-profile:v",
                if plan.codec == VideoCodec::H264Videotoolbox {
                    "high"
                } else {
                    "main"
                },
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &plan.bitrate.to_string(),
            ]);
        }
        VideoCodec::H264Software => {
            command.args([
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &plan.bitrate.to_string(),
            ]);
        }
        VideoCodec::Ffv1 if plan.container == Container::Matroska => {
            command.args(["-c:v", "ffv1", "-pix_fmt", "bgra"]);
        }
        VideoCodec::Prores if plan.container == Container::Mov => {
            command.args(["-c:v", "prores_aw", "-pix_fmt", "yuv422p10le"]);
        }
        _ => return Err(Error::Unsupported("encoder and container combination")),
    }
    command.args([
        "-color_range",
        "tv",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-colorspace",
        "bt709",
    ]);
    if let Some(frames) = tuning.b_frames {
        command.args(["-bf", &frames.to_string()]);
    }
    if let Some(gop) = tuning.group_of_pictures {
        command.args(["-g", &gop.to_string()]);
    }
    if plan.container != Container::Matroska {
        if let Some(scale) = tuning.track_timescale {
            command.args(["-video_track_timescale", &scale.to_string()]);
        }
        if tuning.fast_start {
            if let Some(bytes) = front_index {
                command.args(["-moov_size", &bytes.to_string()]);
            } else {
                command.args(["-movflags", "+faststart"]);
            }
        }
    }
    command.args([
        "-f",
        match plan.container {
            Container::Mp4 => "mp4",
            Container::Mov => "mov",
            Container::Matroska => "matroska",
        },
    ]);
    Ok(())
}

/// Sequential RGB preview tap of the same filter graph used by video export.
/// The caller owns presentation timing and a bounded queue.
pub struct VideoPreviewStream {
    stdout: ChildStdout,
    _child: process::ChildGuard,
    _grants: tom_media_process::Grant,
    width: u32,
    height: u32,
    frame_bytes: usize,
    frames: u64,
    next: u64,
    rate: Time,
}

impl VideoPreviewStream {
    pub fn open(
        encoder: &Path,
        plan: &VideoPlan,
        inputs: Vec<Input>,
        frame_bytes: u64,
        workspace_bytes: u64,
    ) -> Result<Self> {
        let width = plan.width;
        let height = plan.height;
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|count| count.checked_mul(3))
            .filter(|count| *count > 0 && *count <= frame_bytes)
            .ok_or(Error::Limit)?;
        let mut command = Command::new(encoder);
        command.args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-nostdin",
            "-filter_complex_threads",
            "4",
        ]);
        let media = inputs.iter().map(|input| &input.media).collect::<Vec<_>>();
        let files = inputs
            .iter()
            .map(|input| input.file.try_clone())
            .collect::<std::io::Result<Vec<_>>>()?;
        let grants = tom_media_process::grant(&mut command, &files, None)?;
        compile_video(
            &mut command,
            plan,
            &media,
            &grants.descriptors,
            workspace_bytes,
            true,
            None,
        )?;
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut child = process::ChildGuard::new(child);
        let stdout = child.child().stdout.take().ok_or(Error::Backend)?;
        Ok(Self {
            stdout,
            _child: child,
            _grants: grants,
            width,
            height,
            frame_bytes: bytes.try_into().map_err(|_| Error::Limit)?,
            frames: plan.frames,
            next: 0,
            rate: plan.rate,
        })
    }

    pub fn read(&mut self, cancel: &Cancel) -> Result<Option<super::VideoFrame>> {
        cancel.check()?;
        if self.next == self.frames {
            return Ok(None);
        }
        let mut samples = vec![0u8; self.frame_bytes];
        let mut pending = &mut samples[..];
        while !pending.is_empty() {
            cancel.check()?;
            if tom_media_process::ready(&self.stdout, process::POLL)? {
                let read = self.stdout.read(pending)?;
                if read == 0 {
                    return Err(Error::Backend);
                }
                pending = &mut pending[read..];
            }
        }
        let first = self.next;
        self.next += 1;
        let interval = tom_core::Span::new(
            frames_to_time(first, self.rate)?,
            frames_to_time(self.next, self.rate)?,
        )?;
        Ok(Some(super::VideoFrame {
            width: self.width,
            height: self.height,
            pts: i64::try_from(first).map_err(|_| Error::Limit)?,
            interval: Some(interval),
            rgb24: Arc::new(super::FramePixels::new(samples)),
        }))
    }
}
