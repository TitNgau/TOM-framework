//! Sample-accurate, bounded gain streams for the backend's vectorized multiplier.
use super::pipeline::{AudioMix, GainPoint};
use crate::{Cancel, Error, Result};
use std::{
    fs::File,
    io::{self, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    time::Duration,
};

pub(crate) struct Curve<'a> {
    pub track: usize,
    pub frames: u64,
    pub points: &'a [GainPoint],
    pub gain: f64,
    output: UnixStream,
}

impl<'a> Curve<'a> {
    pub(crate) fn prepare(
        mix: &'a AudioMix,
        files: &mut Vec<File>,
        capacity: usize,
    ) -> Result<Vec<Self>> {
        let mut curves = Vec::new();
        for (track, clip) in mix
            .clips
            .iter()
            .enumerate()
            .filter(|(_, clip)| !clip.envelope.is_empty())
        {
            if files.len() >= capacity {
                return Err(Error::Limit);
            }
            let frames = mix
                .frames
                .checked_sub(clip.at)
                .filter(|frames| *frames > 0)
                .ok_or(Error::Limit)?;
            let (input, output) = UnixStream::pair()?;
            output.set_write_timeout(Some(Duration::from_millis(100)))?;
            files.push(File::from(OwnedFd::from(input)));
            curves.push(Self {
                track,
                frames,
                points: &clip.envelope,
                gain: clip.gain,
                output,
            });
        }
        Ok(curves)
    }

    pub(crate) fn write(self, cancel: &Cancel) -> Result<()> {
        const BLOCK: usize = 8192;
        let mut output = self.output;
        let mut block = vec![0; BLOCK * 8];
        let mut sample = 0;
        let mut edge = 0;
        while sample < self.frames {
            let count = (self.frames - sample).min(BLOCK as u64) as usize;
            let mut out = &mut block[..count * 8];
            for cell in out.chunks_exact_mut(8) {
                while self
                    .points
                    .get(edge + 1)
                    .is_some_and(|p| p.sample <= sample)
                {
                    edge += 1;
                }
                let current = self.points[edge];
                let level = if let Some(next) = self.points.get(edge + 1).filter(|_| !current.hold)
                {
                    current.value
                        + (next.value - current.value) * (sample - current.sample) as f64
                            / (next.sample - current.sample) as f64
                } else {
                    current.value
                };
                cell.copy_from_slice(&(self.gain * level).to_le_bytes());
                sample += 1;
            }
            while !out.is_empty() {
                cancel.check()?;
                match output.write(out) {
                    Ok(0) => return Err(Error::Backend),
                    Ok(n) => out = &mut out[n..],
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(())
    }
}
