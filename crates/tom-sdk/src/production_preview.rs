//! A bounded source preview with a presentation clock independent of decode.
use crate::{Access, Cancel, Error, Result, Session, session::val};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tom_core::{
    ObjectRef, Span, Time,
    computation::ComputationRef,
    original::{OriginalMedia, OriginalSignal},
};
use tom_local::OriginalBinding;
use tom_media::production::{
    AudioPreviewStream, FrameIndex, VideoFrame,
    pipeline::{Input, PreviewChoice, Program, VideoPlan, VideoPreviewStream, frames_to_time},
};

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
#[serde(deny_unknown_fields)]
pub struct RenderedPreviewRequest {
    pub computation: ComputationRef,
    pub mix: Option<ComputationRef>,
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
    pub buffering: bool,
    pub done: bool,
    pub next_frame: u64,
}

#[derive(Debug)]
pub struct PreviewAudio {
    pub first_sample: u64,
    pub end_sample: u64,
    pub sample_rate: u32,
    pub channels: u32,
    pub f32le: Vec<u8>,
}

struct Presentation {
    picture: VideoFrame,
    audio: Option<PreviewAudio>,
}

#[derive(Debug)]
pub struct PreviewFrame {
    pub ordinal: u64,
    pub frame: VideoFrame,
    pub audio: Option<PreviewAudio>,
    pub lateness: Duration,
    pub present_after: Duration,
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
    pixels: VecDeque<(u64, Presentation)>,
    playing: Option<Clock>,
    armed: bool,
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

    fn arm(&mut self) {
        self.playing = None;
        self.armed = self.next < self.end;
        self.start_when_ready();
    }

    fn start_when_ready(&mut self) {
        if !self.armed
            || self
                .pixels
                .front()
                .is_none_or(|(ordinal, _)| *ordinal != self.next)
        {
            return;
        }
        self.armed = false;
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
        mut read: impl FnMut(u64, &Cancel) -> Result<Presentation> + Send + 'static,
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
                armed: false,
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
                    let frame = read(queued, &signal);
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
            PreviewControl::Play if state.playing.is_none() => state.arm(),
            PreviewControl::Play => {}
            PreviewControl::Pause => {
                state.playing = None;
                state.armed = false;
            }
            PreviewControl::Stop => {
                state.playing = None;
                state.armed = false;
                let first = state.first;
                state.clear(first)?;
            }
            PreviewControl::Seek(next) => {
                if next < state.first || next >= state.end {
                    return Err(Error::invalid("seek outside preview range"));
                }
                state.clear(next)?;
                if state.playing.is_some() || state.armed {
                    state.arm();
                }
            }
            PreviewControl::Speed(speed) => {
                let speed = ratio(speed);
                if !(0.25..=4.0).contains(&speed) {
                    return Err(Error::invalid("preview speed"));
                }
                state.speed = speed;
                if state.playing.is_some() || state.armed {
                    state.arm();
                }
            }
        }
        drop(state);
        self.state.1.notify_all();
        Ok(())
    }

    /// Keep the playhead and transport state when replacing the rendered plan.
    fn restore_transport(&mut self, previous: &Self) -> Result<()> {
        let previous = guard(&previous.state)?;
        let mut state = guard(&self.state)?;
        state.speed = previous.speed;
        if (state.first..state.end).contains(&previous.next) {
            state.clear(previous.next)?;
        }
        if previous.armed || previous.playing.is_some() {
            state.arm();
        }
        drop(state);
        self.state.1.notify_all();
        Ok(())
    }

    /// Consume one frame when due. The caller controls the display cadence.
    pub fn take(&mut self) -> Result<Option<PreviewFrame>> {
        self.take_prepared(Duration::ZERO)
    }

    /// Optionally lend one upcoming frame to a caller with a presentation queue.
    /// Lead time remains bounded to one period on the current playback clock.
    pub fn take_prepared(&mut self, lead: Duration) -> Result<Option<PreviewFrame>> {
        let mut state = guard(&self.state)?;
        if let Some(error) = &state.failed {
            return Err(Error::invalid(error.to_string()));
        }
        state.start_when_ready();
        let Some(clock) = &state.playing else {
            return Ok(None);
        };
        let elapsed = clock.epoch.elapsed();
        let offset = clock.elapsed(state.next)?;
        let deadline = clock.elapsed(state.next.saturating_add(1))?;
        if elapsed.saturating_add(lead.min(deadline - offset)) < offset {
            return Ok(None);
        }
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
                frame: frame.picture,
                audio: frame.audio,
                lateness: elapsed.saturating_sub(offset),
                present_after: offset.saturating_sub(elapsed),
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
            buffering: state.armed,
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

type PreviewSource = (OriginalMedia, OriginalBinding);

fn visual_window(
    plan: &VideoPlan,
    sources: &[PreviewSource],
    start: u64,
    end: u64,
) -> Result<(VideoPlan, Vec<Input>)> {
    let mut window = plan.clone();
    window.frames = end - start;
    window.layers.clear();
    let mut inputs = Vec::new();
    for layer in &plan.layers {
        let first = layer.start_frame.max(start);
        let last = layer.end_frame.min(end);
        if first >= last {
            continue;
        }
        let (media, binding) = sources
            .get(layer.input)
            .ok_or_else(|| Error::invalid("preview input slot"))?;
        let OriginalSignal::Visual(visual) = &media.signal else {
            return Err(Error::ContractMismatch);
        };
        let mut selected = layer.clone();
        if first != layer.start_frame || last != layer.end_frame {
            if layer.fade_in_frames != 0 || layer.fade_out_frames != 0 {
                return Err(
                    tom_media::Error::Unsupported("seeking across an animated layer").into(),
                );
            }
            if visual.duration.is_some() {
                if visual.constant_rate != Some(plan.rate) {
                    return Err(
                        tom_media::Error::Unsupported("seeking across a resampled layer").into(),
                    );
                }
                selected.source = selected
                    .source
                    .checked_add(frames_to_time(first - layer.start_frame, plan.rate)?)?;
            }
        }
        selected.input = inputs.len();
        selected.start_frame = first - start;
        selected.end_frame = last - start;
        window.layers.push(selected);
        inputs.push(Input {
            file: binding.open()?,
            media: media.clone(),
        });
    }
    Ok((window, inputs))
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
        let mut reader = reader;
        reader.make_interactive();
        Preview::new(
            move |frame, cancel| {
                Ok(Presentation {
                    picture: reader.read(frame, cancel)?,
                    audio: None,
                })
            },
            spec,
            rate,
            capacity,
        )
    }

    fn preview_program(
        &self,
        access: Access,
        key: ComputationRef,
    ) -> Result<(Program, Vec<PreviewSource>)> {
        let saved = self.stream_program(access, key)?;
        if saved.definition.implementation != "tom.ffmpeg.streaming" {
            return Err(Error::ContractMismatch);
        }
        let config: crate::production_program::ProgramBindings =
            serde_json::from_str(&saved.configuration)?;
        let mut sources = Vec::with_capacity(config.inputs.len());
        for key in config.inputs {
            let (media, binding) = self.project.original(&key)?;
            Self::check_resource(&self.resources, binding)?;
            sources.push((media.clone(), binding.clone()));
        }
        Ok((config.program, sources))
    }

    /// Preview a saved Visual plan using the same transform and composition
    /// graph as encoding. Caller selects any source representations in the plan.
    pub fn prepare_rendered_preview(
        &self,
        access: Access,
        spec: RenderedPreviewRequest,
    ) -> Result<Preview> {
        access.require(Access::Read)?;
        let (program, sources) = self.preview_program(access, spec.computation)?;
        let Program::Video(mut plan) = program else {
            return Err(Error::invalid("expected Visual computation"));
        };
        let soundtrack = plan.audio.take();
        if spec.first_frame >= spec.end_frame || spec.end_frame > plan.frames {
            return Err(Error::invalid("preview frame range"));
        }
        let rate = plan.rate;
        let first = sources.first().ok_or(Error::ContractMismatch)?.0.key;
        let mix = if let Some(key) = spec.mix {
            if soundtrack.is_some() {
                return Err(Error::invalid("preview already has a soundtrack"));
            }
            let (program, inputs) = self.preview_program(access, key)?;
            let Program::Audio(mix) = program else {
                return Err(Error::invalid("expected Audio mix computation"));
            };
            if frames_to_time(spec.end_frame, rate)?.ceil_sample(mix.rate)? > mix.frames {
                return Err(Error::invalid("mix does not cover preview range"));
            }
            Some((mix, inputs))
        } else {
            None
        };
        let sound_layout = if let Some((mix, _)) = &mix {
            Some((mix.rate, 2))
        } else if let Some(track) = soundtrack {
            let (media, _) = sources.get(track.input).ok_or(Error::ContractMismatch)?;
            let OriginalSignal::Audio(audio) = media.signal else {
                return Err(Error::ContractMismatch);
            };
            Some((
                audio.format.rate,
                media
                    .evidence
                    .stream
                    .channel_count
                    .ok_or(Error::ContractMismatch)?,
            ))
        } else {
            None
        };
        let shared = PreviewRequest {
            original: first,
            proxy: None,
            representation: PreviewChoice::Original,
            first_frame: spec.first_frame,
            end_frame: spec.end_frame,
        };
        let policy = self.production.policy;
        let width = u64::from(plan.width);
        let height = u64::from(plan.height);
        let bytes = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(3))
            .ok_or(tom_media::Error::Limit)?;
        let capacity = policy.preview_frames;
        let audio_bytes = if let Some((sample_rate, channels)) = sound_layout {
            frames_to_time(1, rate)?
                .ceil_sample(sample_rate)?
                .checked_mul(u64::from(channels) * 4)
                .filter(|size| *size <= policy.max_audio_read_bytes)
                .ok_or(tom_media::Error::Limit)?
        } else {
            0
        };
        let queue = bytes
            .checked_add(audio_bytes)
            .and_then(|frame| frame.checked_mul(capacity as u64 + 2))
            .filter(|bytes| *bytes < policy.worker_memory_bytes)
            .ok_or(tom_media::Error::Limit)?;
        let workspace = policy.worker_memory_bytes - queue;
        let backend = self.production.ffmpeg.clone();
        let mut active = None;
        let mut expected = 0;
        let mut sound = None;
        let mut stamps = Vec::<(OriginalBinding, std::fs::File)>::new();
        Preview::new(
            move |ordinal, cancel| {
                if active.is_none() || expected != ordinal {
                    // Release the prior worker before constructing the new seek window.
                    drop(active.take());
                    drop(sound.take());
                    stamps.clear();
                    let (window, inputs) = visual_window(&plan, &sources, ordinal, spec.end_frame)?;
                    for input in &inputs {
                        let (_, binding) = sources
                            .iter()
                            .find(|(media, _)| media.key == input.media.key)
                            .ok_or(Error::ContractMismatch)?;
                        stamps.push((binding.clone(), input.file.try_clone()?));
                    }
                    active = Some(VideoPreviewStream::open(
                        &backend,
                        &window,
                        inputs,
                        policy.max_frame_bytes,
                        workspace,
                    )?);
                    sound = if let Some((mix, sources)) = &mix {
                        let first = frames_to_time(ordinal, rate)?.ceil_sample(mix.rate)?;
                        let end = frames_to_time(spec.end_frame, rate)?.ceil_sample(mix.rate)?;
                        let mut inputs = Vec::with_capacity(sources.len());
                        for (media, binding) in sources {
                            let file = binding.open()?;
                            stamps.push((binding.clone(), file.try_clone()?));
                            inputs.push(Input {
                                file,
                                media: media.clone(),
                            });
                        }
                        Some(AudioPreviewStream::open_mix(
                            mix.clone(),
                            inputs,
                            first,
                            end,
                            workspace,
                        )?)
                    } else if let Some(track) = soundtrack {
                        let (media, binding) =
                            sources.get(track.input).ok_or(Error::ContractMismatch)?;
                        let OriginalSignal::Audio(signal) = media.signal else {
                            return Err(Error::ContractMismatch);
                        };
                        let sample_rate = signal.format.rate;
                        let first = frames_to_time(ordinal, rate)?.ceil_sample(sample_rate)?;
                        let end = frames_to_time(spec.end_frame, rate)?.ceil_sample(sample_rate)?;
                        let sample_time = |n| {
                            Time::new(
                                i64::try_from(n).map_err(|_| tom_media::Error::Limit)?,
                                i64::from(sample_rate),
                            )
                            .map_err(Error::from)
                        };
                        let start = track.source.checked_add(sample_time(first)?)?;
                        let span = sample_time(end - first)?;
                        let file = binding.open()?;
                        let stream = AudioPreviewStream::open(
                            &backend,
                            file.try_clone()?,
                            media,
                            start,
                            span,
                            track.gain,
                        )?;
                        stamps.push((binding.clone(), file));
                        Some(stream)
                    } else {
                        None
                    };
                }
                for (binding, file) in &stamps {
                    binding.verify_open(file)?;
                }
                let mut frame = active
                    .as_mut()
                    .ok_or(Error::ContractMismatch)?
                    .read(cancel)?
                    .ok_or(Error::ContractMismatch)?;
                expected = ordinal.saturating_add(1);
                frame.pts = i64::try_from(ordinal).map_err(|_| tom_media::Error::Limit)?;
                frame.interval = Some(Span::new(
                    frames_to_time(ordinal, rate)?,
                    frames_to_time(expected, rate)?,
                )?);
                let audio = if let Some(stream) = &mut sound {
                    let sample_rate = stream.rate();
                    let first_sample = frames_to_time(ordinal, rate)?.ceil_sample(sample_rate)?;
                    let end_sample = frames_to_time(expected, rate)?.ceil_sample(sample_rate)?;
                    let frames = end_sample - first_sample;
                    let bytes = stream.read(frames, policy.max_audio_read_bytes, cancel)?;
                    Some(PreviewAudio {
                        first_sample,
                        end_sample,
                        sample_rate,
                        channels: stream.channels(),
                        f32le: bytes,
                    })
                } else {
                    None
                };
                for (binding, file) in &stamps {
                    binding.verify_open(file)?;
                }
                Ok(Presentation {
                    picture: frame,
                    audio,
                })
            },
            shared,
            rate,
            capacity,
        )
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
        if matches!(
            op,
            "production_preview_open" | "production_preview_rendered"
        ) {
            if self.production.previews.contains_key(name)
                || self.production.previews.len() >= self.production.policy.max_previews
            {
                return Err(tom_media::Error::Limit.into());
            }
            let preview = if op == "production_preview_open" {
                self.prepare_preview(access, val(req, "spec")?)?
            } else {
                self.prepare_rendered_preview(access, val(req, "spec")?)?
            };
            self.production.previews.insert(name.into(), preview);
            return Ok(json!({"state":"prepared"}));
        }
        if op == "production_preview_refresh" {
            let previous = self
                .production
                .previews
                .get(name)
                .ok_or_else(|| Error::invalid("preview"))?;
            let mut replacement = self.prepare_rendered_preview(access, val(req, "spec")?)?;
            replacement.restore_transport(previous)?;
            let status = replacement.stats()?;
            self.production.previews.insert(name.into(), replacement);
            return Ok(json!(status));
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
            "production_preview_take" => {
                let lead =
                    Duration::from_micros(req.get("lead_us").and_then(Value::as_u64).unwrap_or(0));
                Ok(json!(preview.take_prepared(lead)?.map(|item| json!({
                "ordinal":item.ordinal, "interval":item.frame.interval.map(crate::protocol::range_json),
                "width":item.frame.width, "height":item.frame.height,
                "sha256":req.get("digest").and_then(Value::as_bool).unwrap_or(false)
                    .then(|| item.frame.rgb24.sha256().to_owned()),
                "lateness_us":item.lateness.as_micros(),"present_after_us":item.present_after.as_micros(),
                "audio":item.audio.map(|audio| json!({"first_sample":audio.first_sample,"end_sample":audio.end_sample,
                    "rate":audio.sample_rate,"channels":audio.channels,
                    "sha256":req.get("digest").and_then(Value::as_bool).unwrap_or(false)
                        .then(|| format!("{:x}", Sha256::digest(&audio.f32le)))})),
            }))))
            }
            _ => Err(Error::invalid("preview operation")),
        }
    }
}
