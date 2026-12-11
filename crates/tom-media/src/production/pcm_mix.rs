//! Fused block mixing of same-rate PCM16 on a verified sample grid.
use super::{
    envelope::level_at,
    pipeline::{AudioMix, Input},
};
use crate::{Cancel, Error, Result, continuous::WaveSource};
use std::{
    fs::File,
    io::{BufReader, Read, Write},
    os::fd::OwnedFd,
    os::unix::net::UnixStream,
};
use tom_core::{Time, original::OriginalSignal};

pub(super) fn supported(mix: &AudioMix, inputs: &[Input]) -> bool {
    mix.clips.iter().any(|clip| !clip.envelope.is_empty())
        && mix.clips.iter().all(|clip| {
            inputs.get(clip.input).is_some_and(|source| {
                let media = &source.media;
                clip.low_pass_hz.is_none() && media.evidence.container == "wav"
                    && media.evidence.stream.codec == "pcm_s16le"
                    && media.evidence.stream.channel_count == Some(1)
                    && media.evidence.stream.source_start == Some(Time::ZERO)
                    && matches!(media.signal, OriginalSignal::Audio(audio) if audio.format.rate == mix.rate)
            })
        })
}

pub(super) struct Mixer {
    input: File,
    output: UnixStream,
    readers: Vec<BufReader<File>>,
}

impl Mixer {
    pub(super) fn prepare(mix: &AudioMix, inputs: &[Input]) -> Result<Self> {
        let (receive, output) = UnixStream::pair()?;
        let mut readers = Vec::with_capacity(mix.clips.len());
        for clip in &mix.clips {
            let file = inputs
                .get(clip.input)
                .ok_or(Error::Backend)?
                .file
                .try_clone()?;
            let reader = WaveSource::from_file(file)
                .and_then(|source| source.pcm16_file(clip.sample, mix.rate))
                .map_err(|error| Error::Invalid(error.to_string()))?;
            readers.push(reader);
        }
        Ok(Self {
            input: File::from(OwnedFd::from(receive)),
            output,
            readers,
        })
    }

    pub(super) fn descriptor(&self) -> Result<File> {
        Ok(self.input.try_clone()?)
    }

    pub(super) fn write(mut self, mix: &AudioMix, cancel: &Cancel) -> Result<()> {
        drop(self.input);
        const BLOCK: usize = 32 * 1024;
        let mut bytes = vec![0; BLOCK * 2];
        let mut accumulation = vec![0.0f64; BLOCK];
        let mut pcm = vec![0; BLOCK * 8];
        let mut edges = vec![0; mix.clips.len()];
        let [left, right] = mix.stereo;
        for start in (0..mix.frames).step_by(BLOCK) {
            cancel.check()?;
            let count = (mix.frames - start).min(BLOCK as u64) as usize;
            accumulation[..count].fill(0.0);
            for ((clip, source), edge) in mix.clips.iter().zip(&mut self.readers).zip(&mut edges) {
                let first = start.max(clip.at);
                let last = (start + count as u64).min(clip.at.saturating_add(clip.extent));
                if last <= first {
                    continue;
                }
                let dest = &mut accumulation[(first - start) as usize..(last - start) as usize];
                let chunk = &mut bytes[..2 * dest.len()];
                source.read_exact(chunk)?;
                if clip.envelope.is_empty() {
                    // Match FFmpeg's F32 volume output for the native PCM inputs.
                    let gain = clip.gain as f32 / 32768.0;
                    for (value, part) in dest.iter_mut().zip(chunk.chunks_exact(2)) {
                        *value +=
                            f64::from(f32::from(i16::from_le_bytes([part[0], part[1]])) * gain);
                    }
                } else {
                    let base = first - clip.at;
                    for (offset, (value, part)) in
                        dest.iter_mut().zip(chunk.chunks_exact(2)).enumerate()
                    {
                        let level = level_at(&clip.envelope, base + offset as u64, edge);
                        let input = f64::from(i16::from_le_bytes([part[0], part[1]])) / 32768.0;
                        *value += input * (clip.gain * level);
                    }
                }
            }
            for (frame, value) in pcm.chunks_exact_mut(8).zip(&accumulation[..count]) {
                frame[..4].copy_from_slice(&((value * left) as f32).to_le_bytes());
                frame[4..].copy_from_slice(&((value * right) as f32).to_le_bytes());
            }
            self.output.write_all(&pcm[..count * 8])?;
        }
        Ok(())
    }
}
