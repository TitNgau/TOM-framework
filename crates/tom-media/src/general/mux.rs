use super::*;
use crate::{Error, process::Pipe};
use std::{fs::OpenOptions, path::PathBuf, process::Command};

pub struct MkvSources<'a> {
    pub visual: &'a Path,
    pub signal: &'a VisualSignal,
    pub rate: FrameRate,
    pub audio: Option<(&'a Path, AudioSignal)>,
}
impl MkvSources<'_> {
    /// Writes a lossless, finite Matroska stream. Container timestamps have the muxer's tick resolution.
    pub fn write(&self, out: &mut dyn Write, max: u64, cancel: &Cancel) -> Result<u64> {
        let format = self.signal;
        if format.boundaries.len() < 2
            || format.pixels != PixelFormat::Rgba8
            || format.rotation != 0
            || format.color.alpha != Alpha::Straight
            || format.color.transfer.as_deref() != Some("iec61966-2-1")
            || format.color.primaries.as_deref() != Some("bt709")
            || format.color.matrix.as_deref() != Some("gbr")
            || format.color.range.as_deref() != Some("pc")
        {
            return Err(Error::Unsupported(
                "mux needs a fixed-grid composition in canonical sRGB",
            ));
        }
        for (i, &time) in format.boundaries.iter().enumerate() {
            if self
                .rate
                .time(u32::try_from(i).map_err(|_| Error::Limit)?)?
                != time
            {
                return Err(Error::Unsupported(
                    "export grid differs from stored frame times",
                ));
            }
        }
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &format!("{}x{}", format.width, format.height),
            "-framerate",
            &format!("{}/{}", self.rate.numerator, self.rate.denominator),
            "-i",
        ])
        .arg(self.visual);
        let mut audio_codec = None;
        if let Some((path, signal)) = &self.audio {
            if signal.duration()? != *format.boundaries.last().unwrap()
                || signal.format.valid_bits != signal.format.sample.bits()
            {
                return Err(Error::Unsupported(
                    "mux needs matching audio extent and full storage precision",
                ));
            }
            let (repr, codec) = match signal.format.sample {
                SampleFormat::S16Le => ("s16le", "pcm_s16le"),
                SampleFormat::S24Le => ("s24le", "pcm_s24le"),
                SampleFormat::S32Le => ("s32le", "pcm_s32le"),
                SampleFormat::F32Le => ("f32le", "pcm_f32le"),
                SampleFormat::F64Le => return Err(Error::Unsupported("mux F64")),
            };
            cmd.args([
                "-protocol_whitelist",
                "file",
                "-f",
                repr,
                "-ar",
                &signal.format.rate.to_string(),
                "-ac",
                "1",
                "-i",
            ])
            .arg(path);
            audio_codec = Some(codec);
        }
        cmd.args([
            "-map",
            "0:v:0",
            "-c:v",
            "ffv1",
            "-threads:v",
            "1",
            "-pix_fmt",
            "bgra",
            "-color_range",
            "pc",
            "-color_trc",
            "iec61966-2-1",
            "-color_primaries",
            "bt709",
            "-colorspace",
            "rgb",
        ]);
        if let Some(codec) = audio_codec {
            cmd.args(["-map", "1:a:0", "-c:a", codec]);
        }
        cmd.args(["-f", "matroska", "pipe:1"]);
        let mut pipe = Pipe::spawn(&mut cmd)?;
        let mut buf = [0; 64 * 1024];
        let mut total = 0;
        loop {
            let count = pipe.read(&mut buf, cancel)?;
            if count == 0 {
                break;
            }
            total += count as u64;
            if total > max {
                return Err(Error::Limit);
            }
            out.write_all(&buf[..count])?;
        }
        Ok(total)
    }

    /// Publish an encoder result without clobbering an existing authorized output.
    pub fn export(&self, target: &Path, max: u64, cancel: &Cancel) -> Result<u64> {
        publish_output(target, cancel, |file| self.write(file, max, cancel))
    }
}

pub(super) fn publish_output(
    target: &Path,
    cancel: &Cancel,
    write: impl FnOnce(&mut dyn Write) -> Result<u64>,
) -> Result<u64> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| Error::Backend)?;
    let path = target.with_file_name(format!(".tom-output-{:032x}", u128::from_be_bytes(nonce)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let pending = Pending(path);
    let written = write(&mut file)?;
    file.sync_all()?;
    cancel.check()?;
    std::fs::hard_link(&pending.0, target)?;
    Ok(written)
}

struct Pending(PathBuf);
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
