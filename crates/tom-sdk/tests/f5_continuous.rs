use serde_json::json;
use std::{
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use tom_core::{Span, Time};
use tom_sdk::continuous::*;

const AUDIO: Format = Format::Audio {
    rate: 48_000,
    channels: 1,
};
const DELAY: u64 = 397;

fn plan(expected: Option<u64>, block: usize) -> Plan {
    Plan {
        id: RunId::fresh().unwrap(),
        origin: Time::ZERO,
        max_units: block,
        depth: 8,
        byte_budget: 128 * 1024,
        expected_units: expected,
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: 48000,
        trace_limit: 16384,
        trace_stride: 1,
        software_clock: None,
    }
}
fn value(n: u64) -> f32 {
    ((n % 4096) as i16 - 2048) as f32 / 8192.0
}

struct Generator {
    remaining: Option<u64>,
    index: u64,
    pause: Duration,
    block: usize,
}
impl Generator {
    fn new(remaining: Option<u64>, max: usize) -> Self {
        Self {
            remaining,
            index: 0,
            pause: Duration::ZERO,
            block: max,
        }
    }
}
impl Source for Generator {
    fn format(&self) -> Format {
        AUDIO
    }
    fn read(&mut self, block: &mut Payload, c: &Control) -> Result<Option<Input>> {
        c.wait(self.pause)?;
        let pcm = block.audio()?;
        let size = self
            .block
            .min(pcm.len())
            .min(self.remaining.unwrap_or(u64::MAX) as usize);
        if size == 0 {
            return Ok(None);
        }
        for (i, dst) in pcm[..size].iter_mut().enumerate() {
            *dst = value(self.index + i as u64);
        }
        self.index += size as u64;
        if let Some(remaining) = &mut self.remaining {
            *remaining -= size as u64;
        }
        Ok(Some(Input {
            units: size,
            interval: None,
        }))
    }
}
fn complete(report: &Report, input: u64, tail: u64) {
    assert!(
        matches!(report.end, End::Eos | End::Stopped),
        "{:?}",
        report.end
    );
    assert_eq!(report.progress.produced, input);
    assert_eq!(report.progress.accepted, input);
    assert_eq!(report.progress.processed, input);
    assert_eq!(report.progress.delivered, input);
    assert_eq!(report.progress.tail, tail);
    assert_eq!(report.progress.rejected, 0);
    assert_eq!(report.in_queue_unprocessed, 0);
    assert_eq!(report.accepted_undelivered, 0);
    assert!(report.peaks.iter().all(|&p| p <= 8));
}
struct Reference {
    n: Option<u64>,
    pos: u64,
    sequence: u64,
    delay: Option<u64>,
    change: Option<u64>,
}
impl Reference {
    fn new(n: Option<u64>, delay: Option<u64>) -> Self {
        Self {
            n,
            pos: 0,
            sequence: 0,
            delay,
            change: None,
        }
    }
}
impl Sink for Reference {
    fn write(&mut self, block: &Block, data: &Payload, control: &Control) -> Result<()> {
        block.require_run(control.id())?;
        let end = self.pos + block.units as u64;
        assert_eq!((block.start, block.sequence), (self.pos, self.sequence));
        assert_eq!(
            block.interval,
            Span::new(
                Time::new(self.pos as i64, 48000)?,
                Time::new(end as i64, 48000)?
            )?
        );
        if block.tail {
            if self.n.is_none() {
                self.n = Some(block.start);
            }
            assert!(self.n.unwrap() <= block.start);
        }
        for (i, sample) in (self.pos..end).zip(data.audio_samples(block.units)?) {
            let x = |n: u64| {
                if self.n.is_some_and(|end| end <= n) {
                    0.0
                } else {
                    value(n)
                }
            };
            let history = self.delay.and_then(|lag| i.checked_sub(lag)).map_or(0.0, x);
            let gain = if self.change.is_some_and(|at| i >= at) {
                0.25
            } else {
                0.5
            };
            assert_eq!(*sample, x(i) + gain * history, "sample {i}");
        }
        self.pos = end;
        self.sequence += 1;
        Ok(())
    }
}

struct Temp {
    path: PathBuf,
    keep: bool,
}
impl Temp {
    fn new(name: &str) -> Self {
        let (path, keep) = match std::env::var_os("TOM_F5_CORE_OUT") {
            Some(path) => (PathBuf::from(path).join(name), true),
            None => (
                std::env::temp_dir()
                    .join(format!("tom-f5-{name}-{}", RunId::fresh().unwrap().session)),
                false,
            ),
        };
        fs::create_dir_all(&path).unwrap();
        Self { path, keep }
    }
    fn evidence(&self, name: &str, value: &impl serde::Serialize) {
        serde_json::to_writer(
            BufWriter::new(File::create(self.path.join(name)).unwrap()),
            value,
        )
        .unwrap();
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[test]
fn exact_audio_across_blocks_tail_parameters_and_replayed_range() {
    let n = 48113;
    let folder = Temp::new("reference");
    for block in [128, 256, 513] {
        let source = Generator::new(Some(n), block);
        let sink =
            FloatWav::create(&folder.path.join(format!("reference-{block}.wav")), AUDIO).unwrap();
        let receipt = sink.receipt();
        let report = launch(
            plan(Some(n), block),
            source,
            vec![Box::new(Delay::new(DELAY as usize, 0.5).unwrap())],
            RequiredBranches(Reference::new(Some(n), Some(DELAY)), sink),
            None,
        )
        .unwrap()
        .join()
        .unwrap();
        complete(&report, n, DELAY);
        let last = &report
            .traces
            .iter()
            .rev()
            .find(|m| !m.block.tail)
            .unwrap()
            .block;
        assert_eq!(last.units, n as usize % block);
        folder.evidence(
            &format!("run-{block}.json"),
            &json!({"report":report,"pcm":receipt.published().unwrap()}),
        );
    }
    let mut src = Generator::new(Some(n), 256);
    src.pause = Duration::from_micros(200);
    let clock = plan(Some(n), 256);
    let stage = Delay::new(DELAY as usize, 0.5).unwrap();
    let window = ReplayWindow::new(
        FloatWav::create(&folder.path.join("replay.wav"), AUDIO).unwrap(),
        1201..8192,
        AUDIO,
        &[stage.capability()],
    )
    .unwrap();
    let mut oracle = Reference::new(Some(n), Some(DELAY));
    oracle.change = Some(16384);
    let run = launch(
        clock,
        src,
        vec![Box::new(stage)],
        RequiredBranches(oracle, window),
        None,
    )
    .unwrap();
    let c = run.control();
    let p = Parameter {
        unit: 16384,
        stage: 0,
        id: 0,
        value: 0.25,
    };
    c.schedule(c.id(), p).unwrap();
    assert!(c.schedule(c.id().next_generation().unwrap(), p).is_err());
    assert!(c.schedule(c.id(), p).is_err());
    let report = run.join().unwrap();
    complete(&report, n, DELAY);
    assert_eq!(report.parameter_count, 1);
    assert_eq!(report.recent_parameters[0].unit, p.unit);
    assert!(c.schedule(c.id(), p).is_err());
    folder.evidence("parameter-replay.json", &report);
}

#[test]
fn unknown_end_without_model_and_observable_throttling() {
    let folder = Temp::new("unknown");
    let mut source = Generator::new(None, 256);
    source.pause = Duration::from_micros(150);
    let sink = FloatWav::create(&folder.path.join("unknown.wav"), AUDIO).unwrap();
    let receipt = sink.receipt();
    let run = launch(
        plan(None, 256),
        source,
        vec![Box::new(Delay::new(DELAY as usize, 0.5).unwrap())],
        RequiredBranches(Reference::new(None, Some(DELAY)), sink),
        None,
    )
    .unwrap();
    let control = run.control();
    until(|| control.progress().delivered >= 48113);
    control.stop();
    let report = run.join().unwrap();
    assert!(matches!(report.end, End::Stopped));
    complete(&report, report.progress.delivered, DELAY);
    assert!(report.progress.delivered >= 48113);
    assert!(report.not_produced.is_none());
    folder.evidence(
        "unknown.json",
        &json!({"report":report,"pcm":receipt.published().unwrap()}),
    );
}

fn until(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "run did not reach requested boundary");
        thread::sleep(Duration::from_millis(1));
    }
}

struct Stall(Duration);
impl Sink for Stall {
    fn write(&mut self, _: &Block, _: &Payload, c: &Control) -> Result<()> {
        c.wait(self.0)
    }
}

#[test]
fn slow_detachable_branch_and_required_backpressure() {
    let folder = Temp::new("fanout");
    let n = 48_113;
    let slow = Stall(Duration::from_millis(2));
    let primary = RequiredBranches(slow, Reference::new(Some(n), None));
    let monitor = Monitor::new(2, Stall(Duration::from_secs(10)));
    let report = launch(
        plan(Some(n), 256),
        Generator::new(Some(n), 256),
        vec![],
        primary,
        Some(monitor),
    )
    .unwrap()
    .join()
    .unwrap();
    complete(&report, n, 0);
    assert_eq!(report.monitor_peak, 2);
    assert_eq!(
        report.monitor_missing_from,
        Some(report.monitor_delivered_units)
    );
    assert!(report.full_events.iter().all(|&n| n > 0));
    folder.evidence("fanout.json", &report);
}

#[test]
fn mix_uses_declared_coordinates_with_different_supply_boundaries() {
    let folder = Temp::new("mix");
    let mk = || {
        let mut late = Generator::new(Some(1000), 19);
        late.pause = Duration::from_micros(20);
        (
            (Box::new(late) as Box<dyn Source>, 100..1100),
            (
                Box::new(Generator::new(Some(1101), 113)) as Box<dyn Source>,
                0..1101,
            ),
        )
    };
    let (a, b) = mk();
    assert!(AlignedAudio::new(a, b, 256, GapPolicy::Reject).is_err());
    let (a, b) = mk();
    let mix = AlignedAudio::new(a, b, 256, GapPolicy::Silence).unwrap();
    struct Check;
    impl Sink for Check {
        fn write(&mut self, b: &Block, data: &Payload, _: &Control) -> Result<()> {
            for (n, &pcm) in (b.start..).zip(data.audio_samples(b.units)?) {
                let x = if (100..1100).contains(&n) {
                    value(n - 100)
                } else {
                    0.0
                };
                assert_eq!(pcm, value(n) + x);
            }
            Ok(())
        }
    }
    let wav = FloatWav::create(&folder.path.join("mix.wav"), AUDIO).unwrap();
    let run = launch(
        plan(Some(1101), 256),
        mix,
        vec![],
        RequiredBranches(Check, wav),
        None,
    )
    .unwrap();
    let report = run.join().unwrap();
    complete(&report, 1101, 0);
    folder.evidence("mix.json", &report);
}

struct InvalidSource;
impl Source for InvalidSource {
    fn format(&self) -> Format {
        AUDIO
    }
    fn read(&mut self, p: &mut Payload, _: &Control) -> Result<Option<Input>> {
        p.audio()?[0] = f32::NAN;
        Ok(Some(Input {
            units: 1,
            interval: None,
        }))
    }
}
struct FaultStage(bool);
impl Computation for FaultStage {
    fn capability(&self) -> Capability {
        Capability {
            id: "test.fault".into(),
            version: "1".into(),
            history: History::Stateless,
            tail: Tail::Zero,
            delay_samples: 0,
        }
    }
    fn activate(&mut self, _: Format, _: usize, _: &Control) -> Result<()> {
        Ok(())
    }
    fn process(&mut self, _: &Block, data: &mut Payload, c: &Control) -> Result<()> {
        if self.0 {
            c.wait(Duration::from_millis(500))?;
        } else {
            data.audio()?[0] = f32::INFINITY;
        }
        Ok(())
    }
}

#[test]
fn invalid_media_overload_and_cooperative_cancel_leave_files_intact() {
    let folder = Temp::new("faults");
    let filename = folder.path.join("unused.wav");
    let make_sink = || FloatWav::create(&filename, AUDIO).unwrap();
    let bad_input = launch(
        plan(Some(64), 256),
        InvalidSource,
        vec![],
        make_sink(),
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    assert!(matches!(bad_input.end, End::Failed(Fault::Invalid(_))));
    assert_eq!(bad_input.rejected_range, Some((0, 1)));
    let bad_output = launch(
        plan(Some(1024), 256),
        Generator::new(Some(1024), 256),
        vec![Box::new(FaultStage(false))],
        make_sink(),
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    assert!(matches!(bad_output.end, End::Failed(Fault::Invalid(_))));
    assert_eq!(bad_output.progress.delivered, 0);
    let n = 48000;
    let mut configuration = plan(Some(n), 256);
    configuration.non_waiting = true;
    let over = launch(
        configuration,
        Generator::new(Some(n), 256),
        vec![Box::new(FaultStage(true))],
        make_sink(),
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    assert!(matches!(over.end, End::Failed(Fault::Overload)));
    assert_eq!(over.peaks[0], 8);
    assert_eq!(over.progress.rejected, 256);
    assert!(over.not_produced.unwrap() > 0);
    assert!(!filename.exists());
    let run = launch(
        plan(Some(n), 256),
        Generator::new(Some(n), 256),
        vec![Box::new(FaultStage(true))],
        make_sink(),
        None,
    )
    .unwrap();
    let ctl = run.control();
    until(|| ctl.progress().accepted >= 256);
    let start = Instant::now();
    ctl.cancel();
    let cancelled = run.join().unwrap();
    assert!(matches!(cancelled.end, End::Failed(Fault::Cancelled)));
    assert!(!filename.exists());
    let sink = make_sink();
    fs::write(&filename, b"existing user output").unwrap();
    let file = launch(
        plan(Some(1024), 256),
        Generator::new(Some(1024), 256),
        vec![],
        sink,
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    assert!(matches!(file.end, End::Failed(Fault::Io(_))));
    assert_eq!(fs::read(&filename).unwrap(), b"existing user output");
    assert!(!folder.path.read_dir().unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tom-stream")
    }));
    folder.evidence("faults.json",&json!({"invalid_input":bad_input,"invalid_output":bad_output,
        "overload":over,"cancelled":cancelled,"cancel_elapsed_ns":start.elapsed().as_nanos(),"file":file}));
}

struct Frames {
    next: u32,
    n: u32,
}
impl Source for Frames {
    fn format(&self) -> Format {
        Format::Visual {
            width: 48,
            height: 32,
        }
    }
    fn read(&mut self, data: &mut Payload, c: &Control) -> Result<Option<Input>> {
        c.check()?;
        if self.next == self.n {
            return Ok(None);
        }
        for (pixel, rgba) in data.visual()?.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            rgba.copy_from_slice(&[
                (pixel % 48) as u8 * 5,
                (pixel / 48) as u8 * 7,
                self.next as u8 * 3,
                192,
            ]);
        }
        let edge = |i: u32| Time::new(i64::from(i) * 1001, 24000);
        let interval = Span::new(edge(self.next)?, edge(self.next + 1)?)?;
        self.next += 1;
        Ok(Some(Input {
            units: 1,
            interval: Some(interval),
        }))
    }
}
struct PixelFile {
    output: BufWriter<File>,
    frames: Arc<AtomicU64>,
}
impl Sink for PixelFile {
    fn write(&mut self, b: &Block, data: &Payload, c: &Control) -> Result<()> {
        c.wait(Duration::from_millis(2))?;
        assert_eq!(b.start, self.frames.load(Relaxed));
        self.output.write_all(data.rgba()?)?;
        self.frames.fetch_add(1, Relaxed);
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        self.output.flush().map_err(Into::into)
    }
}

#[test]
fn visual_frame_identity_time_backpressure_and_cancel() {
    let n = 37;
    let folder = Temp::new("visual");
    let filename = folder.path.join("frames.rgba");
    let f = PixelFile {
        output: BufWriter::new(File::create(&filename).unwrap()),
        frames: Arc::new(AtomicU64::new(0)),
    };
    let report = launch(
        plan(Some(n), 1),
        Frames {
            next: 0,
            n: n as u32,
        },
        vec![],
        f,
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    complete(&report, n, 0);
    assert!(report.full_events.iter().any(|&n| n > 0));
    for (i, mark) in report.traces.iter().enumerate() {
        assert_eq!(
            mark.block.interval.start(),
            Time::new(i as i64 * 1001, 24000).unwrap()
        );
    }
    let mut input = File::open(filename).unwrap();
    let mut actual = vec![0; 48 * 32 * 4];
    for n in 0..n {
        input.read_exact(&mut actual).unwrap();
        for (i, px) in actual.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(
                *px,
                [(i % 48) as u8 * 5, (i / 48) as u8 * 7, n as u8 * 3, 192]
            );
        }
    }
    let run = launch(
        plan(Some(n), 1),
        Frames {
            next: 0,
            n: n as u32,
        },
        vec![],
        Stall(Duration::from_secs(2)),
        None,
    )
    .unwrap();
    let control = run.control();
    until(|| control.progress().accepted >= 1);
    control.cancel();
    let cancelled = run.join().unwrap();
    assert!(matches!(cancelled.end, End::Failed(Fault::Cancelled)));
    folder.evidence(
        "visual.json",
        &json!({"report":report,"cancelled":cancelled}),
    );
}

#[test]
#[ignore = "release-mode 60 second file and 20 minute sample-by-sample acceptance"]
fn minute_outputs_and_twenty_minute_bounded_history() {
    let folder = Temp::new("long");
    let size = 2_880_000;
    for reference in [false, true] {
        let name = if reference {
            "reference-60s"
        } else {
            "direct-60s"
        };
        let wav = FloatWav::create(&folder.path.join(format!("{name}.wav")), AUDIO).unwrap();
        let receipt = wav.receipt();
        let delay = reference.then_some(DELAY);
        let stages: Vec<Box<dyn Computation>> = delay
            .into_iter()
            .map(|n| Box::new(Delay::new(n as usize, 0.5).unwrap()) as Box<dyn Computation>)
            .collect();
        let report = launch(
            plan(Some(size), 256),
            Generator::new(Some(size), 256),
            stages,
            RequiredBranches(Reference::new(Some(size), delay), wav),
            None,
        )
        .unwrap()
        .join()
        .unwrap();
        complete(&report, size, delay.unwrap_or(0));
        folder.evidence(
            &format!("{name}.json"),
            &json!({"report":report,"pcm":receipt.published().unwrap()}),
        );
    }
    let size = 57_600_000;
    let mut cfg = plan(Some(size), 256);
    cfg.trace_stride = 512;
    cfg.trace_limit = 512;
    let report = launch(
        cfg,
        Generator::new(Some(size), 256),
        vec![Box::new(Delay::new(DELAY as usize, 0.5).unwrap())],
        Reference::new(Some(size), Some(DELAY)),
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    complete(&report, size, DELAY);
    assert_eq!(report.allocated_media_bytes, 19 * 256 * 4);
    assert!(report.traces.len() < 512);
    folder.evidence("history-20m.json", &report);
}

#[test]
fn negotiate_real_stereo_time_grid_and_reject_unsupported_history() {
    struct Stereo {
        index: u64,
    }
    impl Source for Stereo {
        fn format(&self) -> Format {
            Format::Audio {
                rate: 44100,
                channels: 2,
            }
        }
        fn read(&mut self, p: &mut Payload, _: &Control) -> Result<Option<Input>> {
            let n = (773 - self.index).min(127);
            if n == 0 {
                return Ok(None);
            }
            for (i, frame) in p.audio()?[..2 * n as usize]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .enumerate()
            {
                let x = value(self.index + i as u64);
                *frame = [x, -x];
            }
            self.index += n;
            Ok(Some(Input {
                units: n as usize,
                interval: None,
            }))
        }
    }
    struct StereoCheck;
    impl Sink for StereoCheck {
        fn write(&mut self, b: &Block, p: &Payload, _: &Control) -> Result<()> {
            assert_eq!(b.interval.start(), Time::new(b.start as i64, 44100)?);
            for (n, frame) in (b.start..).zip(p.audio_samples(b.units * 2)?.as_chunks::<2>().0) {
                let source = if n < 773 { value(n) } else { 0.0 };
                let history = n.checked_sub(2).map_or(0.0, value);
                assert_eq!(*frame, [source + 0.5 * history, -source - 0.5 * history]);
            }
            Ok(())
        }
    }
    let report = launch(
        plan(Some(773), 127),
        Stereo { index: 0 },
        vec![Box::new(Delay::new(2, 0.5).unwrap())],
        StereoCheck,
        None,
    )
    .unwrap()
    .join()
    .unwrap();
    complete(&report, 773, 2);
    assert!(vst3::supports_format(Stereo { index: 0 }.format(), 127).is_ok());
    assert!(
        vst3::supports_format(
            Format::Audio {
                rate: 48000,
                channels: 3
            },
            256
        )
        .is_err()
    );
    let settings = vst3::Settings {
        worker: PathBuf::from("/unavailable-worker"),
        plugin: PathBuf::from("/unavailable-plugin"),
        timeout: Duration::from_secs(1),
        class_id: None,
    };
    let (native, _) = vst3::Vst3::new(settings, vec![], None).unwrap();
    let replay = ReplayWindow::new(Stall(Duration::ZERO), 0..256, AUDIO, &[]).unwrap();
    let error = launch(
        plan(Some(773), 127),
        Generator::new(Some(773), 127),
        vec![Box::new(native)],
        replay,
        None,
    );
    assert!(
        matches!(error,Err(Fault::Invalid(diagnostic)) if diagnostic.contains("origin replay"))
    );
}
