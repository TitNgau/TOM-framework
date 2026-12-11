//! Rolling audio tap for frame-clocked previews.
use super::{
    pcm_mix,
    pipeline::{AudioMix, Input, Program, check_program, open_input},
    process::{ChildGuard, POLL},
};
use crate::{Cancel, Error, Result};
use std::{
    fs::File,
    io::Read,
    os::fd::AsFd,
    path::Path,
    process::{ChildStdout, Command, Stdio},
    thread::{self, JoinHandle},
};
use tom_core::{
    Time,
    original::{OriginalMedia, OriginalSignal},
};

enum AudioTransport {
    Decoder {
        stdout: ChildStdout,
        _child: ChildGuard,
        _grant: tom_media_process::Grant,
    },
    Mix {
        input: Option<File>,
        writer: Option<JoinHandle<Result<()>>>,
        cancel: Cancel,
    },
}

pub struct AudioPreviewStream {
    transport: AudioTransport,
    rate: u32,
    channels: u32,
}

impl AudioPreviewStream {
    pub fn open(
        encoder: &Path,
        file: File,
        media: &OriginalMedia,
        from: Time,
        span: Time,
        gain: f64,
    ) -> Result<Self> {
        let OriginalSignal::Audio(audio) = &media.signal else {
            return Err(Error::Unsupported("expected Audio"));
        };
        let rate = audio.format.rate;
        let channels = media.evidence.stream.channel_count.ok_or(Error::Backend)?;
        if !gain.is_finite()
            || span <= Time::ZERO
            || from < Time::ZERO
            || rate == 0
            || channels == 0
        {
            return Err(Error::Invalid("audio preview interval".into()));
        }
        let timestamp = media
            .evidence
            .stream
            .source_start
            .unwrap_or(Time::ZERO)
            .checked_add(from)?;
        let end = timestamp.checked_add(span)?;
        let seek = timestamp.checked_add(Time::new(-2, 1)?)?.max(Time::ZERO);
        let start_pts = sample_timestamp(timestamp, rate)?;
        let end_pts = sample_timestamp(end, rate)?;
        let filter = format!(
            "asettb=1/{rate},atrim=start_pts={start_pts}:end_pts={end_pts},asetpts=PTS-STARTPTS,volume={gain}"
        );
        let mut command = Command::new(encoder);
        let grant = tom_media_process::grant(&mut command, &[file], None)?;
        let fd = grant.descriptors[0];
        // Decode from before the requested window, keeping the file's timestamps
        // so demuxer seek and codec priming cannot change the returned samples.
        command.args([
            "-hide_banner",
            "-v",
            "error",
            "-nostdin",
            "-copyts",
            "-seek_timestamp",
            "1",
        ]);
        open_input(&mut command, fd, seek, false, false)?;
        let child = command
            .args([
                "-map",
                &format!("0:{}", media.evidence.stream.stream),
                "-vn",
                "-af",
                &filter,
                "-c:a",
                "pcm_f32le",
                "-f",
                "f32le",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut child = ChildGuard::new(child);
        let stdout = child.child().stdout.take().ok_or(Error::Backend)?;
        Ok(Self {
            transport: AudioTransport::Decoder {
                stdout,
                _child: child,
                _grant: grant,
            },
            rate,
            channels,
        })
    }

    /// Read a window of the same PCM mix used for export, keeping the original
    /// sample coordinates for gain changes and clip alignment.
    pub fn open_mix(
        plan: AudioMix,
        inputs: Vec<Input>,
        first: u64,
        end: u64,
        workspace: u64,
    ) -> Result<Self> {
        if first >= end || end > plan.frames || !pcm_mix::supported(&plan, &inputs) {
            return Err(Error::Unsupported(
                "preview mix expects a same-rate PCM16 computation with a gain envelope",
            ));
        }
        let media = inputs.iter().map(|input| &input.media).collect::<Vec<_>>();
        check_program(&Program::Audio(plan.clone()), &media, workspace)?;
        let mixer = pcm_mix::Mixer::prepare_window(&plan, &inputs, first)?;
        let input = Some(mixer.descriptor()?);
        let cancel = Cancel::default();
        let signal = cancel.clone();
        let rate = plan.rate;
        let writer = thread::Builder::new()
            .name("tom-preview-audio".into())
            .spawn(move || mixer.write_window(&plan, first, end, &signal))?;
        Ok(Self {
            transport: AudioTransport::Mix {
                input,
                writer: Some(writer),
                cancel,
            },
            rate,
            channels: 2,
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
    pub fn channels(&self) -> u32 {
        self.channels
    }

    pub fn read(&mut self, frames: u64, bytes: u64, cancel: &Cancel) -> Result<Vec<u8>> {
        let size = frames
            .checked_mul(u64::from(self.channels) * 4)
            .filter(|n| *n <= bytes)
            .ok_or(Error::Limit)?;
        let mut samples = vec![0; size.try_into().map_err(|_| Error::Limit)?];
        match &mut self.transport {
            AudioTransport::Decoder { stdout, .. } => read_samples(stdout, &mut samples, cancel)?,
            AudioTransport::Mix { input, .. } => {
                read_samples(input.as_mut().ok_or(Error::Backend)?, &mut samples, cancel)?
            }
        }
        Ok(samples)
    }
}

impl Drop for AudioPreviewStream {
    fn drop(&mut self) {
        if let AudioTransport::Mix {
            input,
            writer,
            cancel,
        } = &mut self.transport
        {
            cancel.cancel();
            drop(input.take());
            if let Some(job) = writer.take() {
                let _ = job.join();
            }
        }
    }
}

fn sample_timestamp(time: Time, rate: u32) -> Result<i64> {
    let (numerator, denominator) = time.parts();
    let product = i128::from(numerator) * i128::from(rate);
    i64::try_from(-(-product).div_euclid(i128::from(denominator))).map_err(|_| Error::Limit)
}

fn read_samples(
    stream: &mut (impl Read + AsFd),
    mut pending: &mut [u8],
    cancel: &Cancel,
) -> Result<()> {
    while !pending.is_empty() {
        cancel.check()?;
        if tom_media_process::ready(stream, POLL)? {
            let value = stream.read(pending)?;
            if value == 0 {
                return Err(Error::Backend);
            }
            pending = &mut pending[value..];
        }
    }
    Ok(())
}
