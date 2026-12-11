use super::{FrameIndex, FrameIndexEvidence, process::ReaderProcess};
use crate::{Cancel, Error, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    ops::Deref,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
};
use tom_core::{Span, original::VisualExtent};

#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts: i64,
    pub interval: Option<Span>,
    pub rgb24: Arc<FramePixels>,
}

#[derive(Debug)]
pub struct FramePixels {
    bytes: Vec<u8>,
    digest: OnceLock<String>,
}

impl FramePixels {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            digest: OnceLock::new(),
        }
    }

    pub fn sha256(&self) -> &str {
        self.digest
            .get_or_init(|| format!("{:x}", Sha256::digest(&self.bytes)))
    }
}

impl Deref for FramePixels {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct FrameCacheStats {
    pub hits: u64,
    pub decoded: u64,
    pub decoder_steps: u64,
    pub seeks: u64,
    pub evicted: u64,
    pub retained_bytes: u64,
}

/// A single decoder owns its seek position. Cache entries are scoped to this
/// already verified source, member, index and RGB24 interpretation.
pub struct FrameReader {
    worker: PathBuf,
    file: File,
    stream: u32,
    process: Option<ReaderProcess>,
    index: FrameIndex,
    shape: (u32, u32),
    frame_bytes: usize,
    interactive: bool,
    cache_bytes: u64,
    cache: VecDeque<(u64, VideoFrame)>,
    last: Option<u64>,
    stats: FrameCacheStats,
}

impl FrameReader {
    pub fn open(
        worker: &Path,
        file: File,
        stream: u32,
        extent: &VisualExtent,
        index: FrameIndex,
        frame_budget: u64,
        cache_bytes: u64,
    ) -> Result<Self> {
        index.validate()?;
        if index.points.len() as u64 != extent.frames {
            return Err(Error::Replaced);
        }
        let bytes = u64::from(extent.width)
            .checked_mul(u64::from(extent.height))
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or(Error::Limit)?;
        if bytes == 0 || bytes > frame_budget {
            return Err(Error::Limit);
        }
        Ok(Self {
            worker: worker.into(),
            file,
            stream,
            process: None,
            index,
            shape: (extent.width, extent.height),
            frame_bytes: bytes.try_into().map_err(|_| Error::Limit)?,
            interactive: false,
            cache_bytes,
            cache: VecDeque::new(),
            last: None,
            stats: FrameCacheStats::default(),
        })
    }

    pub fn index(&self) -> &FrameIndex {
        &self.index
    }

    /// Request low scheduling latency for a reader dedicated to playback.
    pub fn make_interactive(&mut self) {
        self.interactive = true;
    }

    pub fn stats(&self) -> FrameCacheStats {
        self.stats
    }

    pub fn read(&mut self, position: u64, cancel: &Cancel) -> Result<VideoFrame> {
        cancel.check()?;
        if let Some(cached) = self.cache.iter().position(|(slot, _)| *slot == position) {
            let entry = self.cache.remove(cached).unwrap();
            let frame = entry.1.clone();
            self.cache.push_back(entry);
            self.stats.hits += 1;
            return Ok(frame);
        }
        let output = self.decode(position, cancel);
        if output.is_err() {
            self.last = None;
            self.process = None;
        }
        let result = output?;
        if self.frame_bytes as u64 <= self.cache_bytes {
            let bytes = self.frame_bytes as u64;
            while self.stats.retained_bytes > self.cache_bytes - bytes {
                self.cache.pop_front();
                self.stats.retained_bytes -= bytes;
                self.stats.evicted += 1;
            }
            self.stats.retained_bytes += bytes;
            self.cache.push_back((position, result.clone()));
        }
        Ok(result)
    }

    fn decode(&mut self, position: u64, cancel: &Cancel) -> Result<VideoFrame> {
        let slot = usize::try_from(position).map_err(|_| Error::Limit)?;
        let target = self
            .index
            .points
            .get(slot)
            .ok_or(Error::Invalid("frame index out of range".into()))?;
        let still = self.index.evidence == FrameIndexEvidence::Still;
        let sequential = self.last.is_some_and(|last| {
            position > last
                && (position - last <= 8 || target.anchor <= self.index.points[last as usize].pts)
        }) || self.process.is_none()
            && (still || target.anchor == self.index.points[0].pts);
        if self.process.is_none() {
            use std::io::{Seek, SeekFrom};
            (&self.file).seek(SeekFrom::Start(0))?;
            let mut command = Command::new(&self.worker);
            if self.interactive {
                command.env("TOM_FRAME_READER_INTERACTIVE", "1");
            }
            let decoder_budget = (self.frame_bytes as u64)
                .checked_mul(2)
                .ok_or(Error::Limit)?;
            command.args([&self.stream.to_string(), &decoder_budget.to_string()]);
            self.process = Some(ReaderProcess::start(command, &self.file)?);
        }
        let worker = self.process.as_mut().unwrap();
        worker.order(&format!(
            "{} {} {}\n",
            target.pts,
            target.anchor,
            i64::from(sequential)
        ))?;
        let reply = worker.reply_line(128, cancel)?;
        let mut fields = reply.split_ascii_whitespace();
        let status = fields.next();
        let pts = fields.next().and_then(|f| f.parse::<i64>().ok());
        let width = fields.next().and_then(|f| f.parse::<u32>().ok());
        let height = fields.next().and_then(|f| f.parse::<u32>().ok());
        let decoded_steps = fields
            .next()
            .and_then(|f| f.parse::<u64>().ok())
            .unwrap_or(1);
        if (status, pts, width, height)
            != (
                Some("ok"),
                Some(target.pts),
                Some(self.shape.0),
                Some(self.shape.1),
            )
        {
            return Err(Error::Invalid(format!(
                "frame decoder reply: {}",
                reply.trim()
            )));
        }
        let mut bytes = vec![0; self.frame_bytes];
        worker.bytes(&mut bytes, cancel)?;
        let interval = if still {
            None
        } else {
            let end = self
                .index
                .points
                .get(slot + 1)
                .map_or(self.index.end, |point| point.pts);
            Some(Span::new(
                self.index.elapsed(target.pts)?,
                self.index.elapsed(end)?,
            )?)
        };
        self.last = Some(position);
        self.stats.decoded += 1;
        self.stats.decoder_steps = self.stats.decoder_steps.saturating_add(decoded_steps);
        self.stats.seeks += u64::from(!sequential);
        Ok(VideoFrame {
            width: self.shape.0,
            height: self.shape.1,
            pts: target.pts,
            interval,
            rgb24: Arc::new(FramePixels::new(bytes)),
        })
    }
}
