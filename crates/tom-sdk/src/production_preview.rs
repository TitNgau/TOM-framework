//! A bounded source preview with a presentation clock independent of decode.
use crate::{Access, Cancel, Error, Result, Session, production::VerifiedReader, session::val};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tom_core::{ObjectRef, Time, original::OriginalSignal};
use tom_media::production::{FrameIndex, VideoFrame, pipeline::PreviewChoice};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub original: ObjectRef,
    pub proxy: Option<ObjectRef>,
    pub representation: PreviewChoice,
    pub first_frame: u64,
    pub end_frame: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewControl {
    Play,
    Pause,
    Stop,
    Seek(u64),
    Speed(Time),
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct PreviewStats {
    pub decoded: u64,
    pub delivered: u64,
    pub dropped: u64,
    pub late: u64,
    pub underflow: u64,
    pub max_buffered: usize,
    pub buffered: usize,
    pub playing: bool,
    pub done: bool,
    pub next_frame: u64,
}

#[derive(Debug)]
pub struct PreviewFrame {
    pub ordinal: u64,
    pub frame: VideoFrame,
    pub lateness: Duration,
}

struct Clock {
    epoch: Instant,
    anchor: u64,
    period_seconds: f64,
}
impl Clock {
    fn elapsed(&self, frame: u64) -> Result<Duration> {
        Duration::try_from_secs_f64(frame.saturating_sub(self.anchor) as f64 * self.period_seconds)
            .map_err(|_| tom_media::Error::Limit.into())
    }
}

struct State {
    first: u64,
    end: u64,
    next: u64,
    generation: u64,
    pixels: VecDeque<(u64, VideoFrame)>,
    playing: Option<Clock>,
    speed: f64,
    rate: f64,
    stats: PreviewStats,
    failed: Option<Error>,
}
impl State {
    fn clear(&mut self, next: u64) -> Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(tom_media::Error::Limit)?;
        self.next = next;
        self.pixels.clear();
        Ok(())
    }

    fn play(&mut self) {
        self.playing = Some(Clock {
            epoch: Instant::now(),
            anchor: self.next,
            period_seconds: 1.0 / (self.rate * self.speed),
        });
    }
}

type Shared = (Mutex<State>, Condvar);

pub struct Preview {
    state: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    cancel: Cancel,
}

fn guard(shared: &Shared) -> Result<MutexGuard<'_, State>> {
    shared.0.lock().map_err(|_| Error::invalid("preview state"))
}

fn exact_grid(original: &FrameIndex, proxy: &FrameIndex) -> Result<()> {
    if original.points.len() != proxy.points.len()
        || original.elapsed(original.end)? != proxy.elapsed(proxy.end)?
    {
        return Err(Error::ContractMismatch);
    }
    if original.time_base == proxy.time_base
        && original.points.first() == proxy.points.first()
        && original
            .points
            .iter()
            .zip(&proxy.points)
            .all(|(a, b)| a.pts == b.pts)
    {
        return Ok(());
    }
    for (a, b) in original.points.iter().zip(&proxy.points) {
        if original.elapsed(a.pts)? != proxy.elapsed(b.pts)? {
            return Err(Error::ContractMismatch);
        }
    }
    Ok(())
}

impl Preview {
    fn new(
        mut reader: VerifiedReader,
        spec: PreviewRequest,
        rate: Time,
        capacity: usize,
    ) -> Result<Self> {
        let state = Arc::new((
            Mutex::new(State {
                first: spec.first_frame,
                end: spec.end_frame,
                next: spec.first_frame,
                generation: 0,
                pixels: VecDeque::with_capacity(capacity),
                playing: None,
                speed: 1.0,
                rate: ratio(rate),
                stats: PreviewStats::default(),
                failed: None,
            }),
            Condvar::new(),
        ));
        let shared = state.clone();
        let cancel = Cancel::default();
        let signal = cancel.clone();
        let worker = thread::Builder::new()
            .name("tom-source-preview".into())
            .spawn(move || {
                tom_media::production::interactive_thread();
                let mut queued = spec.first_frame;
                let mut generation = 0;
                loop {
                    let Ok(mut state) = guard(&shared) else { break };
                    loop {
                        if signal.check().is_err() {
                            return;
                        }
                        if generation != state.generation {
                            generation = state.generation;
                            queued = state.next;
                        }
                        queued = queued.max(state.next);
                        if (state.pixels.len() < capacity && queued < state.end)
                            || state.failed.is_some()
                        {
                            break;
                        }
                        let Ok(next) = shared.1.wait(state) else {
                            return;
                        };
                        state = next;
                    }
                    if state.failed.is_some() {
                        return;
                    }
                    drop(state);
                    let frame = reader.read(queued, &signal);
                    let Ok(mut state) = guard(&shared) else { break };
                    if generation == state.generation {
                        match frame {
                            Ok(frame) => {
                                state.stats.decoded += 1;
                                if queued >= state.next {
                                    state.pixels.push_back((queued, frame));
                                    state.stats.max_buffered =
                                        state.stats.max_buffered.max(state.pixels.len());
                                }
                            }
                            Err(error) => {
                                state.failed = Some(error);
                                return;
                            }
                        }
                    }
                    queued += 1;
                }
            })?;
        Ok(Self {
            state,
            worker: Some(worker),
            cancel,
        })
    }

    pub fn control(&mut self, command: PreviewControl) -> Result<()> {
        let mut state = guard(&self.state)?;
        match command {
            PreviewControl::Play if state.playing.is_none() && state.next < state.end => {
                state.play()
            }
            PreviewControl::Play => {}
            PreviewControl::Pause => {
                state.playing = None;
            }
            PreviewControl::Stop => {
                state.playing = None;
                let first = state.first;
                state.clear(first)?;
            }
            PreviewControl::Seek(next) => {
                if next < state.first || next >= state.end {
                    return Err(Error::invalid("seek outside preview range"));
                }
                state.clear(next)?;
                if state.playing.is_some() {
                    state.play();
                }
            }
            PreviewControl::Speed(speed) => {
                let speed = ratio(speed);
                if !(0.25..=4.0).contains(&speed) {
                    return Err(Error::invalid("preview speed"));
                }
                state.speed = speed;
                if state.playing.is_some() {
                    state.play();
                }
            }
        }
        drop(state);
        self.state.1.notify_all();
        Ok(())
    }

    /// Consume one frame when due. The caller controls the display cadence.
    pub fn take(&mut self) -> Result<Option<PreviewFrame>> {
        let mut state = guard(&self.state)?;
        if let Some(error) = &state.failed {
            return Err(Error::invalid(error.to_string()));
        }
        let Some(clock) = &state.playing else {
            return Ok(None);
        };
        let elapsed = clock.epoch.elapsed();
        let offset = clock.elapsed(state.next)?;
        if elapsed < offset {
            return Ok(None);
        }
        let deadline = clock.elapsed(state.next.saturating_add(1))?;
        let late = elapsed >= deadline;
        let next = state.next;
        let frame = if state
            .pixels
            .front()
            .is_some_and(|(ordinal, _)| *ordinal == next)
        {
            let (ordinal, frame) = state.pixels.pop_front().unwrap();
            state.stats.delivered += 1;
            state.stats.late += u64::from(late);
            Some(PreviewFrame {
                ordinal,
                frame,
                lateness: elapsed - offset,
            })
        } else if late {
            state.stats.underflow += 1;
            state.stats.dropped += 1;
            None
        } else {
            return Ok(None);
        };
        state.next += 1;
        if state.next == state.end {
            state.playing = None;
        }
        drop(state);
        self.state.1.notify_all();
        Ok(frame)
    }

    pub fn stats(&self) -> Result<PreviewStats> {
        let state = guard(&self.state)?;
        if let Some(error) = &state.failed {
            return Err(Error::invalid(error.to_string()));
        }
        Ok(PreviewStats {
            buffered: state.pixels.len(),
            playing: state.playing.is_some(),
            done: state.next == state.end,
            next_frame: state.next,
            ..state.stats
        })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Ok(_state) = guard(&self.state) {
            self.cancel.cancel();
        }
        self.state.1.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn ratio(value: Time) -> f64 {
    let parts = value.parts();
    parts.0 as f64 / parts.1 as f64
}

impl Session {
    pub fn prepare_preview(&self, access: Access, spec: PreviewRequest) -> Result<Preview> {
        access.require(Access::Read)?;
        let original = self.original_media(access, spec.original)?;
        let OriginalSignal::Visual(signal) = &original.signal else {
            return Err(Error::invalid("preview expects a Visual source"));
        };
        let rate = signal
            .constant_rate
            .ok_or_else(|| Error::invalid("preview expects a constant frame grid"))?;
        if spec.first_frame >= spec.end_frame || spec.end_frame > signal.frames {
            return Err(Error::invalid("preview frame range"));
        }
        let reader = self.open_original_video(access, spec.original)?;
        let reader = match spec.representation {
            PreviewChoice::Original => reader,
            PreviewChoice::Proxy => {
                let key = spec
                    .proxy
                    .ok_or_else(|| Error::invalid("explicit proxy required"))?;
                let proxy = self.open_original_video(access, key)?;
                exact_grid(reader.index(), proxy.index())?;
                proxy
            }
        };
        let capacity = self.production.policy.preview_frames;
        let budget = self.production.policy.worker_memory_bytes;
        let selected = match spec.representation {
            PreviewChoice::Original => spec.original,
            PreviewChoice::Proxy => spec.proxy.unwrap(),
        };
        let OriginalSignal::Visual(signal) = &self.original_media(access, selected)?.signal else {
            return Err(Error::invalid("preview expects a Visual source"));
        };
        let bytes = u64::from(signal.width)
            .checked_mul(u64::from(signal.height))
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or(tom_media::Error::Limit)?;
        if bytes
            .checked_mul(capacity as u64 + 2)
            .is_none_or(|bytes| bytes > budget)
        {
            return Err(tom_media::Error::Limit.into());
        }
        Preview::new(reader, spec, rate, capacity)
    }

    pub(crate) fn production_preview_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
    ) -> Result<Value> {
        access.require(Access::Read)?;
        let name = crate::protocol::field(req, "request")?;
        tom_core::computation::identifier(name)?;
        if op == "production_preview_open" {
            if self.production.previews.contains_key(name)
                || self.production.previews.len() >= self.production.policy.max_previews
            {
                return Err(tom_media::Error::Limit.into());
            }
            let preview = self.prepare_preview(access, val(req, "spec")?)?;
            self.production.previews.insert(name.into(), preview);
            return Ok(json!({"state":"prepared"}));
        }
        if op == "production_preview_close" {
            return Ok(json!({"closed": self.production.previews.remove(name).is_some()}));
        }
        let preview = self
            .production
            .previews
            .get_mut(name)
            .ok_or_else(|| Error::invalid("preview"))?;
        match op {
            "production_preview_status" => Ok(json!(preview.stats()?)),
            "production_preview_control" => {
                preview.control(val(req, "control")?)?;
                Ok(json!(preview.stats()?))
            }
            "production_preview_take" => Ok(json!(preview.take()?.map(|item| json!({
                "ordinal":item.ordinal, "interval":item.frame.interval.map(crate::protocol::range_json),
                "width":item.frame.width, "height":item.frame.height,
                "sha256":req.get("digest").and_then(Value::as_bool).unwrap_or(false)
                    .then(|| format!("{:x}", Sha256::digest(&item.frame.rgb24))),
                "lateness_us":item.lateness.as_micros(),
            })))),
            _ => Err(Error::invalid("preview operation")),
        }
    }
}
