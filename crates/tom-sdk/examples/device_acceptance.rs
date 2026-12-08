//! Independent engineering harness using only documented SDK and public Core Audio adapter.
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tom_core::Time;
use tom_local::Project;
use tom_sdk::{
    Access, CoreAudio, Session,
    continuous::{
        self as stream,
        vst3::{self, Observation, Settings, Vst3},
        *,
    },
    device::*,
};

type Outcome<T> = std::result::Result<T, Box<dyn Error>>;
const RATE: u32 = 48_000;
const LOW_LEVEL_TRIAL_PEAK: f32 = 0.014;
const PERIOD: usize = 512;
const FORMAT: Format = Format::Audio {
    rate: RATE,
    channels: 1,
};
fn signal(n: u64, end: u64) -> f32 {
    let silence = 2 * PERIOD as u64;
    if n < silence || n >= end - u64::from(RATE) {
        return 0.0;
    }
    let age = n - silence;
    let until = end - u64::from(RATE) - n;
    let ramp = age.min(until).min(2400) as i32;
    let saw = (n % 240) as i32;
    let triangle = if saw < 120 { saw - 60 } else { 180 - saw };
    // Exact rational coefficients, converted only once. Sync marker occupies a known low-level window.
    let marked = if (12_800..13_040).contains(&n) { 12 } else { 0 };
    ((triangle + marked) * ramp) as f32 / 67_108_864.0
}

struct Pause;
impl Computation for Pause {
    fn capability(&self) -> Capability {
        Capability {
            id: "trial.injected-computation-pause".into(),
            version: "1".into(),
            history: History::Stateless,
            tail: Tail::Zero,
            delay_samples: 0,
        }
    }
    fn activate(&mut self, _: Format, _: usize, _: &Control) -> stream::Result<()> {
        Ok(())
    }
    fn process(&mut self, block: &Block, _: &mut Payload, ctl: &Control) -> stream::Result<()> {
        if block.sequence == 95 {
            ctl.wait(Duration::from_millis(160))?;
        }
        Ok(())
    }
}

fn json_file(path: &Path, data: &impl std::fmt::Display) -> Outcome<()> {
    let mut file = File::create_new(path)?;
    writeln!(file, "{data}")?;
    Ok(())
}
fn setup_native(
    worker: &Path,
    bypass: bool,
) -> Outcome<(Box<dyn Computation>, Observation, Value)> {
    let settings = Settings {
        worker: worker.to_owned(),
        plugin: PathBuf::from(
            env::var_os("TOM_F6_PLUGIN")
                .ok_or("set TOM_F6_PLUGIN to the authorized CLEAR 1.1.1 bundle")?,
        ),
        class_id: None,
        timeout: Duration::from_secs(4),
    };
    let (info, _) = vst3::inspect(&settings, FORMAT, PERIOD, false)?;
    if info.version != "1.1.1" || info.class_id != "ABCDEF019182FAEB5370746E636C6572" {
        return Err("unexpected CLEAR identity".into());
    }
    let title = if bypass { "Bypass" } else { "Voice Gain" };
    let id = info
        .parameters
        .iter()
        .find(|p| p.title == title)
        .ok_or("missing plugin parameter")?
        .id;
    let (vst, observation) = Vst3::new(settings, vec![(id, 1.0)], None)?;
    Ok((Box::new(vst), observation, json!(info)))
}

type Timing = Arc<Mutex<Vec<(u64, u64, u64)>>>;
struct Generator {
    unit: u64,
    total: Option<u64>,
    timing: Option<Timing>,
    gap: bool,
}
impl Source for Generator {
    fn format(&self) -> Format {
        FORMAT
    }
    fn read(&mut self, payload: &mut Payload, ctl: &Control) -> stream::Result<Option<Input>> {
        if self.total == Some(self.unit) {
            return Ok(None);
        }
        let tick = CoreAudio.host_tick();
        let pos = self.unit;
        if self.gap && pos == 95 * PERIOD as u64 {
            ctl.wait(Duration::from_millis(160))?;
        }
        for sample in &mut payload.audio()?[..PERIOD] {
            *sample = signal(self.unit, self.total.unwrap_or(u64::MAX));
            self.unit += 1;
        }
        if let Some(timing) = &self.timing {
            timing
                .lock()
                .unwrap()
                .push((pos, tick, CoreAudio.host_tick()));
        }
        Ok(Some(Input {
            units: PERIOD,
            interval: None,
        }))
    }
}

type Deliveries = Arc<Mutex<Vec<(u64, u64, u64, u64)>>>;
struct Audit {
    pcm: BufWriter<File>,
    timing: Deliveries,
}
impl Sink for Audit {
    fn write(&mut self, b: &Block, p: &Payload, _: &Control) -> stream::Result<()> {
        let arrived = CoreAudio.host_tick();
        for x in p.audio_samples(b.units)? {
            self.pcm.write_all(&x.to_le_bytes())?;
        }
        self.timing
            .lock()
            .unwrap()
            .push((b.start, arrived, CoreAudio.host_tick(), 0));
        Ok(())
    }
    fn finish(&mut self) -> stream::Result<()> {
        self.pcm.flush().map_err(Into::into)
    }
}

struct Capture {
    trace: BufWriter<File>,
    pcm: Option<BufWriter<File>>,
    sample: Vec<f32>,
    count: u64,
    first: Callback,
    last: Callback,
}
impl Capture {
    fn create(out: &Path, record: bool) -> Outcome<Self> {
        let mut trace = BufWriter::new(File::create_new(out.join("callbacks.csv"))?);
        writeln!(
            trace,
            "begin,submit,end,now_host,output_host,media_start,queued,output_sample,now_sample,flags,now_flags,phase,frames,valid"
        )?;
        let pcm = if record {
            Some(BufWriter::new(File::create_new(
                out.join("submitted.f32le"),
            )?))
        } else {
            None
        };
        Ok(Self {
            trace,
            pcm,
            sample: vec![0.0; PERIOD * 2],
            count: 0,
            first: Callback::default(),
            last: Callback::default(),
        })
    }
    fn get(&mut self, run: &DeviceRun) -> Outcome<()> {
        while let Some(event) = run.take_record(&mut self.sample)? {
            let c = event.callback;
            if self.count == 0 {
                self.first = c;
            }
            self.count += 1;
            self.last = c;
            writeln!(
                self.trace,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                c.begin,
                c.submit,
                c.end,
                c.now_host,
                c.output_host,
                c.media_start,
                c.queued,
                c.output_sample,
                c.now_sample,
                c.flags,
                c.now_flags,
                c.phase,
                c.frames,
                c.valid
            )?;
            if let Some(out) = &mut self.pcm {
                for v in &self.sample[..2 * c.frames as usize] {
                    out.write_all(&v.to_le_bytes())?;
                }
            }
        }
        Ok(())
    }
    fn flush(&mut self) -> Outcome<()> {
        self.trace.flush()?;
        if let Some(pcm) = &mut self.pcm {
            pcm.flush()?;
        }
        Ok(())
    }
}

fn main() -> Outcome<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [mode, out, worker] = args.as_slice() else {
        return Err(
            "usage: f6_device_acceptance MODE OUT VST3_WORKER (use - for a no-plugin case)".into(),
        );
    };
    let mode = mode.to_str().ok_or("invalid mode")?;
    let out = Path::new(out);
    fs::create_dir(out)?;
    let adapter = CoreAudio;
    let info = adapter
        .discover()?
        .into_iter()
        .find(|d| d.available && d.id.uid == "BuiltInSpeakerDevice")
        .ok_or("verified device unavailable")?;
    let before = adapter.inspect()?.ok_or("unavailable")?;
    json_file(&out.join("device-before.json"), &before)?;
    let rated = matches!(mode, "A" | "B" | "C");
    let unknown = mode == "unknown";
    let total = if unknown {
        None
    } else if rated {
        Some(2_928_128)
    } else {
        Some(512 * 270)
    };
    let block_count = total.map_or(0, |n| n as usize / PERIOD);
    let generation = if mode == "restart" { 2 } else { 1 };
    let id = if rated || unknown {
        RunId::fresh()?
    } else {
        RunId {
            session: 0xF60F,
            generation,
        }
    };
    let buffer = Buffering {
        capacity: 4096,
        prebuffer: 3072,
        high: 4096,
        low: 3584,
        warm_callbacks: 4,
        drain_callbacks: 2,
        policy: UnderrunPolicy::SilenceKeepMediaOrder,
    };
    let diagnostics = if unknown {
        Diagnostics {
            slots: 64,
            stride: 16,
            pcm: false,
        }
    } else {
        Diagnostics {
            slots: 256,
            stride: 1,
            pcm: true,
        }
    };
    let mut request = Request {
        endpoint: info.id.clone(),
        input: FORMAT,
        expected_rate: RATE,
        expected_period: PERIOD,
        mapping: ChannelMapping::MonoToStereo,
        buffering: buffer,
        diagnostics,
        peak_limit: LOW_LEVEL_TRIAL_PEAK,
        source_condition: if unknown {
            "generated-live-triangle/1"
        } else {
            "DRT-rated-triangle-marker/1"
        }
        .into(),
        computation_configuration: match mode {
            "B" => "clear-1.1.1-bypass-1",
            "C" | "worker" => "clear-1.1.1-voice-gain-1",
            "parameter" => "clear-1.1.1-voice-gain-boundary",
            _ => "none",
        }
        .into(),
        require_qualified: false,
    };
    let plan = Plan {
        id,
        origin: Time::ZERO,
        max_units: PERIOD,
        depth: 2,
        byte_budget: 32768,
        expected_units: total,
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: 0,
        trace_limit: block_count,
        trace_stride: 1,
        software_clock: None,
    };
    let feed = Arc::new(Mutex::new(Vec::with_capacity(block_count)));
    let delivered = Arc::new(Mutex::new(Vec::with_capacity(block_count)));
    let generator = Generator {
        unit: 0,
        total,
        timing: (!unknown).then_some(feed.clone()),
        gap: mode == "gap",
    };
    let mut stages: Vec<Box<dyn Computation>> = vec![];
    let mut native = None;
    let mut voice = None;
    if matches!(mode, "B" | "C" | "worker" | "parameter") {
        let (stage, observe, description) = setup_native(Path::new(worker), mode == "B")?;
        voice = description["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["title"] == "Voice Gain")
            .and_then(|p| p["id"].as_u64());
        json_file(&out.join("native-discovery.json"), &description)?;
        stages.push(stage);
        native = Some(observe);
    } else if mode == "pause" {
        stages.push(Box::new(Pause));
    }

    let mut authority = if rated || unknown || mode == "smoke" {
        None
    } else {
        let p = Project::create(out.join("authority"))?;
        Some(Session::open(p, out, out, out)?)
    };
    let audit = if unknown {
        None
    } else {
        Some(Box::new(Audit {
            pcm: BufWriter::new(File::create_new(out.join("processed.f32le"))?),
            timing: delivered.clone(),
        }) as Box<dyn Sink>)
    };
    let mut catalog = QualificationCatalog::default();
    if let Some(path) = env::var_os("TOM_F6_QUALIFICATIONS") {
        catalog = serde_json::from_reader(File::open(path)?)?;
        request.require_qualified = true;
    }
    let grant = OutputGrant::for_selected_output_with_peak(info.id.clone(), LOW_LEVEL_TRIAL_PEAK)?;
    let run = tom_sdk::device::launch(
        &adapter,
        &grant,
        &catalog,
        Launch {
            request,
            plan,
            source: Box::new(generator),
            stages,
            audit,
        },
    )?;
    let mut capture = Capture::create(out, !unknown)?;
    let deadline = Instant::now() + Duration::from_secs(if unknown { 140 } else { 82 });
    let mut action = false;
    let mut authority_revision = Value::Null;
    let mut observations = Vec::with_capacity(32);
    let mut next_observation = 0;
    let mut error = None;
    while !run.is_finished() {
        capture.get(&run)?;
        let position = run.position();
        if position.device_frames >= next_observation && unknown {
            observations.push(json!({"position":position,"f5":run.runtime_progress()}));
            next_observation += u64::from(RATE) * 5;
        }
        if !action && position.device_frames >= 50 * PERIOD as u64 && !unknown {
            action = true;
            if let Some(sdk) = authority.as_mut() {
                let before = sdk.call(Access::Query, &json!({"op":"revision"}))?;
                let object = sdk.project().new_object_ref()?;
                let text = tom_core::TextVersion::new(
                    object,
                    "device runtime",
                    tom_core::TextOrigin::Human {
                        author: "f6".into(),
                    },
                )?;
                let edit = tom_core::Edit::RegisterObject(tom_core::ObjectVersion::Text(text));
                let edit = json!({"op":"edit","expected":before["revision"],"edits":[edit]});
                authority_revision = sdk.call(Access::Full, &edit)?;
                authority_revision["object"] = json!(object);
                assert!(sdk.call(Access::Full, &edit).is_err());
                sdk.call(Access::Full, &json!({"op":"save"}))?;
            }
            if mode == "parameter" {
                let event = Parameter {
                    unit: 512 * 140,
                    stage: 0,
                    id: voice.ok_or("missing voice parameter")? as u32,
                    value: 0.75,
                };
                let stale = RunId {
                    session: id.session,
                    generation: id.generation - 1,
                };
                assert!(run.parameter(stale, event).is_err());
                run.parameter(id, event)?;
                assert!(run.parameter(id, event).is_err());
            }
            if mode == "cancel" {
                run.cancel();
            }
            if mode == "worker" {
                let pid = native
                    .as_ref()
                    .and_then(Observation::opened)
                    .ok_or("missing worker pid")?
                    .pid;
                assert!(
                    Command::new("/bin/kill")
                        .args(["-KILL", &pid.to_string()])
                        .status()?
                        .success()
                );
            }
        }
        if unknown && !action && position.device_frames >= u64::from(RATE) * 121 {
            action = true;
            run.stop();
        }
        if Instant::now() >= deadline {
            error = Some("acceptance harness watchdog expired");
            run.cancel();
        }
        thread::sleep(Duration::from_millis(2));
    }
    capture.get(&run)?;
    capture.flush()?;
    let report = run.join()?;
    let p = report.position;
    if mode == "parameter" {
        assert_eq!(report.runtime.parameter_count, 1);
    }
    let stale = Block {
        run: RunId {
            session: id.session,
            generation: id.generation - 1,
        },
        sequence: 0,
        start: 0,
        units: PERIOD,
        interval: tom_core::Span::new(Time::ZERO, Time::new(PERIOD as i64, i64::from(RATE))?)?,
        tail: false,
    };
    assert!(stale.require_run(id).is_err());
    json_file(
        &out.join("formal.json"),
        &json!({"report":report,"observations":observations,"clock":info,
        "records":capture.count,"watchdog":error}),
    )?;
    json_file(
        &out.join("hal.json"),
        &json!({"written":p.written,"consumed":p.submitted,
        "rated_target":total.unwrap_or(p.submitted),"ring_frames":4096,"ring_stopped":report.released,
        "diagnostic_overflow":u32::from(p.diagnostic_lost>0),"bad_layout":u32::from(p.failed),
        "first_clock":[capture.first.now_sample,capture.first.now_host,capture.first.now_flags],
        "last_clock":[capture.last.now_sample,capture.last.now_host,capture.last.now_flags]}),
    )?;
    json_file(
        &out.join("runtime.json"),
        &json!({"report":report.runtime,"stale_guard":true,
        "feed":*feed.lock().unwrap(),"delivered":*delivered.lock().unwrap(),"error":error.or(report.device_error.as_deref())}),
    )?;
    if let Some(observation) = native {
        let opened = observation.opened();
        let child_reaped = opened.as_ref().is_some_and(|i| {
            !Command::new("/bin/kill")
                .args(["-0", &i.pid.to_string()])
                .output()
                .is_ok_and(|r| r.status.success())
        });
        json_file(
            &out.join("native.json"),
            &json!({"opened":opened,"timings":observation.timings(),"child_reaped":child_reaped}),
        )?;
    }
    if let Some(mut sdk) = authority {
        let current = sdk.call(Access::Query, &json!({"op":"revision"}))?;
        assert_eq!(current["revision"], authority_revision["revision"]);
        drop(sdk);
        let mut reopened = Session::open(Project::open(out.join("authority"))?, out, out, out)?;
        let value = reopened.call(
            Access::Query,
            &json!({"op":"query","kind":"text","key":authority_revision["object"]}),
        )?;
        assert_eq!(value["content"], "device runtime");
        json_file(
            &out.join("authority.json"),
            &json!({"before_reopen":current,"reopened":value}),
        )?;
    }
    json_file(
        &out.join("device-after.json"),
        &adapter.inspect()?.ok_or("device unavailable after run")?,
    )?;
    println!(
        "{} submitted={} underrun={} late={} callbacks={} producer_waits={} {:?}",
        mode,
        p.submitted,
        p.underrun,
        p.late,
        p.callbacks,
        report.producer_waits,
        report.runtime.end
    );
    if report.device_error.is_some() || error.is_some() || !report.released {
        return Err("device run failed".into());
    }
    Ok(())
}
