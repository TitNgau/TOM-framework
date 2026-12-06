use crate::{Result, emit, measured, rss};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    hint::black_box,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tom_core::{Span, Time};
use tom_sdk::continuous::{
    self, AlignedAudio, Block, Capability, Computation, Control, Delay, End, Fault, Format,
    GapPolicy, History, Input, Payload, Plan, RunId, Sink, Source, Tail,
};

const BLOCK: usize = 256;
const RATE: u32 = 48_000;
const N: usize = RATE as usize * 4;
const DELAY: usize = 397;
const PCM: Format = Format::Audio {
    rate: RATE,
    channels: 1,
};

fn base(index: usize) -> f32 {
    (((index % 511) as i32) - 255) as f32 / 512.0
}
#[derive(Clone, Copy)]
enum Mode {
    Passthrough,
    Gain,
    Delay,
    Mix,
}
impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Passthrough => "pass",
            Self::Gain => "gain",
            Self::Delay => "tapped-delay",
            Self::Mix => "two-input-mix",
        }
    }
    fn verify(self, chunk: &[f32], start: usize, source_size: usize) {
        for (offset, x) in chunk.iter().enumerate() {
            let i = start + offset;
            let dry = if i < source_size { base(i) } else { 0.0 };
            let expected = match self {
                Self::Passthrough => dry,
                Self::Gain | Self::Mix => dry * 0.5,
                Self::Delay => {
                    dry + if i >= DELAY && i - DELAY < source_size {
                        base(i - DELAY) * 0.5
                    } else {
                        0.0
                    }
                }
            };
            assert_eq!(
                x.to_bits(),
                expected.to_bits(),
                "sample {i} of {}",
                self.name()
            );
        }
    }
}

fn plan(format: Format, max_units: usize, depth: usize, amount: u64) -> Result<Plan> {
    let slot = format.block_bytes(max_units)?;
    Ok(Plan {
        id: RunId::fresh()?,
        origin: Time::ZERO,
        max_units,
        depth,
        byte_budget: slot * (2 * depth + 3),
        expected_units: Some(amount),
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: DELAY as u64,
        trace_limit: 12,
        trace_stride: 32,
        software_clock: None,
    })
}

struct PcmSource {
    input: Arc<Vec<f32>>,
    position: usize,
}
impl Source for PcmSource {
    fn format(&self) -> Format {
        PCM
    }
    fn read(&mut self, p: &mut Payload, _: &Control) -> continuous::Result<Option<Input>> {
        let dest = p.audio()?;
        let units = dest.len().min(self.input.len() - self.position);
        if units == 0 {
            return Ok(None);
        }
        dest[..units].copy_from_slice(&self.input[self.position..self.position + units]);
        self.position += units;
        Ok(Some(Input {
            units,
            interval: None,
        }))
    }
}

struct AudioCheck {
    mut_position: usize,
    mode: Mode,
}
impl Sink for AudioCheck {
    fn write(&mut self, b: &Block, p: &Payload, c: &Control) -> continuous::Result<()> {
        b.require_run(c.id())?;
        assert_eq!(b.start, self.mut_position as u64);
        self.mode
            .verify(p.audio_samples(b.units)?, self.mut_position, N);
        self.mut_position += b.units;
        Ok(())
    }
    fn finish(&mut self) -> continuous::Result<()> {
        assert_eq!(
            self.mut_position,
            N + if matches!(self.mode, Mode::Delay) {
                DELAY
            } else {
                0
            }
        );
        Ok(())
    }
}

struct Gain;
impl Computation for Gain {
    fn capability(&self) -> Capability {
        Capability {
            id: "rr-a.f32.gain".into(),
            version: "1".into(),
            history: History::Stateless,
            tail: Tail::Zero,
            delay_samples: 0,
        }
    }
    fn activate(&mut self, _: Format, _: usize, _: &Control) -> continuous::Result<()> {
        Ok(())
    }
    fn process(&mut self, b: &Block, p: &mut Payload, _: &Control) -> continuous::Result<()> {
        for x in &mut p.audio()?[..b.units] {
            *x *= 0.5;
        }
        Ok(())
    }
}

fn direct(input: &[f32], mode: Mode) {
    let mut chunk = [0.0; BLOCK];
    let mut history = vec![0.0; DELAY];
    let mut cursor = 0;
    let amount = N + if matches!(mode, Mode::Delay) {
        DELAY
    } else {
        0
    };
    for start in (0..amount).step_by(BLOCK) {
        let take = (N.saturating_sub(start)).min(BLOCK);
        let valid = BLOCK.min(amount - start);
        chunk[..take].copy_from_slice(&input[start.min(N)..start.min(N) + take]);
        chunk[take..valid].fill(0.0);
        match mode {
            Mode::Passthrough => (),
            Mode::Gain => chunk[..valid].iter_mut().for_each(|x| *x *= 0.5),
            Mode::Delay => {
                for sample in &mut chunk[..valid] {
                    let previous = std::mem::replace(&mut history[cursor], *sample);
                    *sample += 0.5 * previous;
                    cursor += 1;
                    if cursor == DELAY {
                        cursor = 0;
                    }
                }
            }
            Mode::Mix => unreachable!(),
        }
        mode.verify(black_box(&chunk[..valid]), start, N);
    }
}
fn sink(mode: Mode) -> AudioCheck {
    AudioCheck {
        mut_position: 0,
        mode,
    }
}

fn checked_report(report: &continuous::Report, mode: Mode, n: usize) {
    assert!(matches!(report.end, End::Eos), "{:?}", report.end);
    assert_eq!(report.progress.delivered, n as u64);
    assert_eq!(
        report.progress.tail,
        if matches!(mode, Mode::Delay) {
            DELAY as u64
        } else {
            0
        }
    );
    assert_eq!(report.progress.rejected, 0);
    assert_eq!(report.in_queue_unprocessed, 0);
    assert_eq!(report.accepted_undelivered, 0);
    assert!(report.peaks.iter().all(|&p| p <= 4));
}
fn report_meta(reports: &[continuous::Report]) -> serde_json::Value {
    json!({"allocated_media_bytes":reports.iter().map(|r|r.allocated_media_bytes).sum::<usize>(),
        "queue_peaks":reports.iter().map(|r|r.peaks).collect::<Vec<_>>(),
        "full_events":reports.iter().map(|r|r.full_events).collect::<Vec<_>>(),
        "first_flow_marks":reports[0].traces,
        "correct":true})
}

pub fn audio(streams: usize) -> Result<()> {
    assert!([1, 8, 32].contains(&streams));
    let (input, setup) = measured(|| Ok(Arc::new((0..N).map(base).collect::<Vec<_>>())))?;
    let modes = if streams == 1 {
        vec![Mode::Passthrough, Mode::Gain, Mode::Delay, Mode::Mix]
    } else {
        vec![Mode::Passthrough, Mode::Gain]
    };
    for mode in modes {
        if !matches!(mode, Mode::Mix) {
            direct(&input, mode);
            let mut times = vec![];
            for _ in 0..3 {
                times.push(
                    measured(|| {
                        for _ in 0..streams {
                            direct(&input, mode);
                        }
                        Ok(())
                    })?
                    .1,
                );
            }
            emit(
                if matches!(mode, Mode::Delay) {
                    "07-runtime"
                } else {
                    "05-audio"
                },
                &format!("direct-serial-{}", mode.name()),
                streams,
                times,
                3 * N * streams,
                json!({"bytes_per_stream":N*4,"rate":RATE,"input_prepare_ns":setup,"block":BLOCK,"correct":true,
                    "valid_per_stream":N,"tail_per_stream":if matches!(mode,Mode::Delay){DELAY}else{0}}),
            );
        }
        let mut temps = vec![];
        for round in 0..=3 {
            let before = rss();
            let start = std::time::Instant::now();
            let mut runs = Vec::new();
            let negative = if matches!(mode, Mode::Mix) {
                Some(Arc::new(input.iter().map(|v| v * -0.5).collect::<Vec<_>>()))
            } else {
                None
            };
            for _ in 0..streams {
                let flow = || PcmSource {
                    input: input.clone(),
                    position: 0,
                };
                let cfg = plan(PCM, BLOCK, 4, N as u64)?;
                let stages: Vec<Box<dyn Computation>> = match mode {
                    Mode::Gain => vec![Box::new(Gain)],
                    Mode::Delay => vec![Box::new(Delay::new(DELAY, 0.5)?)],
                    _ => vec![],
                };
                let run = if let Some(second) = &negative {
                    let b = PcmSource {
                        input: second.clone(),
                        position: 0,
                    };
                    let mix = AlignedAudio::new(
                        (Box::new(flow()), 0..N as u64),
                        (Box::new(b), 0..N as u64),
                        BLOCK,
                        GapPolicy::Reject,
                    )?;
                    continuous::launch(cfg, mix, stages, sink(mode), None)?
                } else {
                    continuous::launch(cfg, flow(), stages, sink(mode), None)?
                };
                runs.push(run);
            }
            let initialized = crate::ns(start.elapsed());
            let reports = runs
                .into_iter()
                .map(|run| run.join())
                .collect::<continuous::Result<Vec<_>>>()?;
            let elapsed = crate::ns(start.elapsed());
            for report in &reports {
                checked_report(report, mode, N);
            }
            if round > 0 {
                let mut meta = report_meta(&reports);
                meta["launch_window_ns"] = json!(initialized);
                meta["after_launch_window_ns"] = json!(elapsed - initialized);
                meta["round"] = json!(round);
                meta["rss_before"] = json!(before);
                meta["rss_after"] = json!(rss());
                meta["input_prepare_ns"] = json!(setup);
                meta["streams"] = json!(streams);
                meta["organization"] = json!(if matches!(mode, Mode::Mix) {
                    "one runtime, two compatible mixed inputs"
                } else {
                    "independent concurrent runtimes"
                });
                meta["source_frames_per_stream"] = json!(N);
                meta["rate"] = json!(RATE);
                meta["block"] = json!(BLOCK);
                temps.push((elapsed, meta));
            }
        }
        let times = temps.iter().map(|x| x.0).collect();
        let details = temps.into_iter().map(|x| x.1).collect::<Vec<_>>();
        emit(
            if matches!(mode, Mode::Delay) {
                "07-runtime"
            } else {
                "05-audio"
            },
            &format!("runtime-{}", mode.name()),
            streams,
            times,
            3 * N * streams,
            json!({"rounds":details,"correct":true}),
        );
    }
    Ok(())
}

const VISUAL_FRAMES: usize = 60;
struct Frames {
    format: Format,
    current: usize,
    called: Arc<AtomicUsize>,
}
impl Source for Frames {
    fn format(&self) -> Format {
        self.format
    }
    fn read(&mut self, p: &mut Payload, _: &Control) -> continuous::Result<Option<Input>> {
        self.called.fetch_add(1, Ordering::Relaxed);
        if self.current == VISUAL_FRAMES {
            return Ok(None);
        }
        p.visual()?.fill(self.current as u8);
        let interval = Span::new(
            Time::new(self.current as i64, 60)?,
            Time::new(self.current as i64 + 1, 60)?,
        )?;
        self.current += 1;
        Ok(Some(Input {
            units: 1,
            interval: Some(interval),
        }))
    }
}
struct FrameSink {
    bytes: usize,
    next: usize,
    digest: Option<Arc<Mutex<Sha256>>>,
}
impl Sink for FrameSink {
    fn write(&mut self, b: &Block, p: &Payload, c: &Control) -> continuous::Result<()> {
        b.require_run(c.id())?;
        assert_eq!(b.start, self.next as u64);
        assert_eq!(b.sequence, self.next as u64);
        assert_eq!(b.interval.start(), Time::new(self.next as i64, 60)?);
        assert_eq!(b.interval.end(), Time::new(self.next as i64 + 1, 60)?);
        let frame = p.rgba()?;
        assert_eq!(frame.len(), self.bytes);
        assert!(black_box(frame).iter().all(|&x| x == self.next as u8));
        if let Some(hash) = &self.digest {
            hash.lock().unwrap().update(frame);
        }
        self.next += 1;
        Ok(())
    }
    fn finish(&mut self) -> continuous::Result<()> {
        assert_eq!(self.next, VISUAL_FRAMES);
        Ok(())
    }
}

struct CancelFrame(Arc<()>);

impl Sink for CancelFrame {
    fn write(&mut self, b: &Block, p: &Payload, c: &Control) -> continuous::Result<()> {
        assert_eq!(b.sequence, 0);
        assert_eq!(p.rgba()?.len(), 33_177_600);
        black_box(&self.0);
        c.cancel();
        c.check()
    }
}

fn check_visual_limits(format: Format, bytes: usize) -> Result<()> {
    let cfg = plan(format, 1, 1, VISUAL_FRAMES as u64)?;
    let configured = continuous::media_layout(format, &cfg, None, bytes)?;
    assert!(matches!(
        continuous::media_layout(format, &cfg, None, bytes - 1),
        Err(Fault::Limit)
    ));
    assert!(matches!(
        continuous::media_layout(format, &cfg, Some(1), bytes),
        Err(Fault::Limit)
    ));
    let mut small = cfg.clone();
    small.byte_budget = configured.total_bytes - 1;
    assert!(matches!(
        continuous::media_layout(format, &small, None, bytes),
        Err(Fault::Limit)
    ));
    assert!(
        continuous::media_layout(
            Format::Visual {
                width: 0,
                height: 2160
            },
            &cfg,
            None,
            bytes
        )
        .is_err()
    );
    assert!(matches!(
        continuous::media_layout(
            Format::Visual {
                width: u32::MAX,
                height: u32::MAX
            },
            &cfg,
            None,
            usize::MAX
        ),
        Err(Fault::Limit)
    ));
    assert!(
        serde_json::from_str::<Format>(r#"{"kind":"yuv420","width":3840,"height":2160}"#).is_err()
    );
    small.max_units = 2;
    assert!(continuous::media_layout(format, &small, None, bytes).is_err());
    let lifetime = Arc::new(());
    let dropped = Arc::downgrade(&lifetime);
    let called = Arc::new(AtomicUsize::new(0));
    let source = Frames {
        format,
        current: 0,
        called: called.clone(),
    };
    let result = continuous::launch_with_block_budget(
        cfg,
        source,
        vec![],
        CancelFrame(lifetime),
        None,
        bytes,
    )?
    .join()?;
    assert!(matches!(result.end, End::Failed(Fault::Cancelled)));
    assert!(dropped.upgrade().is_none());
    emit(
        "06-visual",
        "budget-and-cancellation",
        3840,
        vec![],
        0,
        json!({
        "layout":configured,"correct":true,"source_reads":called.load(Ordering::Relaxed),
        "rejected":["block budget","total budget","monitor budget","zero size","overflow","unsupported layout","invalid block units"],
        "end":result.end,"sink_released":true}),
    );
    Ok(())
}

pub fn visual(width: usize) -> Result<()> {
    let height = match width {
        1920 => 1080,
        3840 => 2160,
        _ => return Err("use 1920 or 3840".into()),
    };
    let format = Format::Visual {
        width: width as u32,
        height,
    };
    let bytes = format.block_bytes(1)?;
    let mut pixels = vec![0_u8; bytes];
    let mut direct = vec![];
    for _ in 0..3 {
        direct.push(
            measured(|| {
                for i in 0..VISUAL_FRAMES {
                    pixels.fill(i as u8);
                    assert!(black_box(&pixels).iter().all(|&p| p == i as u8));
                }
                Ok(())
            })?
            .1,
        );
    }
    emit(
        "06-visual",
        "direct-serial",
        width,
        direct,
        VISUAL_FRAMES * 3,
        json!({"format":format,"frame_bytes":bytes,"payload_copies":0,"correct":true}),
    );
    drop(pixels);
    let mut times = vec![];
    let mut rounds = vec![];
    let mut digest = None;
    for round in 0..=3 {
        let before = rss();
        let called = Arc::new(AtomicUsize::new(0));
        let source = Frames {
            format,
            current: 0,
            called: called.clone(),
        };
        let cfg = plan(format, 1, 1, VISUAL_FRAMES as u64)?;
        let layout = continuous::media_layout(format, &cfg, None, bytes)?;
        let hash = (width == 3840 && round == 0).then(|| Arc::new(Mutex::new(Sha256::new())));
        let sink = FrameSink {
            bytes,
            next: 0,
            digest: hash.clone(),
        };
        let launch = std::time::Instant::now();
        let run = if width == 3840 {
            continuous::launch_with_block_budget(cfg, source, vec![], sink, None, bytes)?
        } else {
            continuous::launch(cfg, source, vec![], sink, None)?
        };
        let launch_ns = crate::ns(launch.elapsed());
        let report = run.join()?;
        let elapsed = crate::ns(launch.elapsed());
        assert!(matches!(report.end, End::Eos), "{:?}", report.end);
        assert_eq!(report.progress.delivered, VISUAL_FRAMES as u64);
        assert_eq!(called.load(Ordering::Relaxed), VISUAL_FRAMES + 1);
        assert_eq!(report.allocated_media_bytes, layout.total_bytes);
        if let Some(hash) = hash {
            let actual = format!("{:x}", hash.lock().unwrap().clone().finalize());
            assert_eq!(
                actual,
                "a0ea00f096a6858d2b68cf91007531d999d9118241ccd8caacf894b77bf9d91f"
            );
            digest = Some(actual);
        }
        if round > 0 {
            times.push(elapsed);
            let mut details = report_meta(&[report]);
            details["frame_bytes"] = json!(bytes);
            details["rss_before"] = json!(before);
            details["rss_after"] = json!(rss());
            details["launch_ns"] = json!(launch_ns);
            details["media_layout"] = json!(layout);
            rounds.push(details);
        }
    }
    emit(
        "06-visual",
        "runtime",
        width,
        times,
        VISUAL_FRAMES * 3,
        json!({"format":format,
        "payload_copies_by_runtime":0,"rounds":rounds,"correct":true,"warm_run_sha256":digest}),
    );
    if width == 3840 {
        check_visual_limits(format, bytes)?;
    }
    Ok(())
}
