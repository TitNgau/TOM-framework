//! Bounded sample-domain reads for verified original Audio members.
use super::process::ChildGuard;
use crate::{Cancel, Error, Result};
use std::{
    fs::File,
    io::Read,
    path::Path,
    process::{Command, Stdio},
};
use tom_core::{
    media::SampleFormat,
    original::{OriginalMedia, OriginalSignal},
};

/// Return an exact, half-open range of the selected source channel.
/// The FFmpeg CLI path counts decoded samples from the start of the stream.
pub fn read_audio_range(
    ffmpeg: &Path,
    file: &File,
    media: &OriginalMedia,
    start: u64,
    end: u64,
    budget: u64,
    cancel: &Cancel,
) -> Result<Vec<u8>> {
    let OriginalSignal::Audio(signal) = media.signal else {
        return Err(Error::Unsupported("expected Audio"));
    };
    if start >= end || end > signal.frames {
        return Err(Error::Invalid("audio sample range".into()));
    }
    let (format, codec, stride) = match signal.format.sample {
        SampleFormat::S16Le => ("s16le", "pcm_s16le", 2),
        SampleFormat::S24Le => ("s24le", "pcm_s24le", 3),
        SampleFormat::S32Le => ("s32le", "pcm_s32le", 4),
        SampleFormat::F32Le => ("f32le", "pcm_f32le", 4),
        SampleFormat::F64Le => ("f64le", "pcm_f64le", 8),
    };
    let size = (end - start)
        .checked_mul(stride)
        .filter(|size| *size <= budget)
        .ok_or(Error::Limit)?;
    let mut command = Command::new(ffmpeg);
    let grant = tom_media_process::grant(&mut command, &[file.try_clone()?], None)?;
    let descriptor = grant.descriptors[0];
    let seek = pcm_seek_base(media, signal.format.rate, start);
    let offset = seek * u64::from(signal.format.rate);
    let mut filter = format!(
        "atrim=start_sample={}:end_sample={}",
        start - offset,
        end - offset
    );
    if seek > 0 {
        command.args(["-ss", &seek.to_string()]);
    }
    if media.evidence.stream.channel_count != Some(1) {
        let channel = media.evidence.channel.ok_or(Error::Backend)?;
        filter.push_str(&format!(",pan=mono|c0=c{channel}"));
    }
    let child = command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            "mov,matroska,wav,flac,mp3",
            "-fd",
            &descriptor.to_string(),
            "-i",
            "fd:",
            "-map",
            &format!("0:{}", media.evidence.stream.stream),
            "-af",
            &filter,
            "-c:a",
            codec,
            "-f",
            format,
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut guard = ChildGuard::new(child);
    let output = guard.child().stdout.take().ok_or(Error::Backend)?;
    let mut data = Vec::with_capacity(size.try_into().map_err(|_| Error::Limit)?);
    let mut bounded = output.take(size.checked_add(1).ok_or(Error::Limit)?);
    let mut block = [0; 64 * 1024];
    loop {
        cancel.check()?;
        if tom_media_process::ready(bounded.get_ref(), super::process::POLL)? {
            let read = bounded.read(&mut block)?;
            if read == 0 {
                break;
            }
            data.extend_from_slice(&block[..read]);
            if data.len() as u64 > size {
                return Err(Error::Replaced);
            }
        }
    }
    guard.wait(cancel)?;
    if data.len() as u64 != size {
        return Err(Error::Replaced);
    }
    Ok(data)
}

/// WAV stores complete PCM samples on a zero-origin grid. The demuxer can
/// skip directly to an integral second and the residual trim stays in samples.
pub(super) fn pcm_seek_base(media: &OriginalMedia, rate: u32, start: u64) -> u64 {
    if media.evidence.container == "wav"
        && media.evidence.stream.codec.starts_with("pcm_")
        && media.evidence.stream.source_start == Some(tom_core::Time::ZERO)
    {
        start / u64::from(rate)
    } else {
        0
    }
}
