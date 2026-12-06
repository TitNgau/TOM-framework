use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};
use tom_core::Time;
use tom_sdk::continuous::*;

#[derive(Default)]
struct Difference {
    previous: Vec<f32>,
}
impl Computation for Difference {
    fn capability(&self) -> Capability {
        Capability {
            id: "example.continuous.first-difference".into(),
            version: "1".into(),
            history: History::OriginReplay,
            tail: Tail::Zero,
            delay_samples: 0,
        }
    }
    fn activate(&mut self, format: Format, _: usize, _: &Control) -> Result<()> {
        let Format::Audio { channels, .. } = format else {
            return Err(Fault::Invalid("first difference requires Audio".into()));
        };
        self.previous = vec![0.0; usize::from(channels)];
        Ok(())
    }
    fn process(&mut self, block: &Block, payload: &mut Payload, control: &Control) -> Result<()> {
        block.require_run(control.id())?;
        let channels = self.previous.len();
        for frame in payload.audio()?[..block.units * channels].chunks_exact_mut(channels) {
            for (sample, prior) in frame.iter_mut().zip(&mut self.previous) {
                let source = *sample;
                *sample -= *prior;
                *prior = source;
            }
        }
        Ok(())
    }
}

struct DifferenceCheck {
    last: f32,
    source: Vec<f32>,
    checked: Arc<AtomicU64>,
}
impl Sink for DifferenceCheck {
    fn write(&mut self, b: &Block, data: &Payload, ctl: &Control) -> Result<()> {
        b.require_run(ctl.id())?;
        let start = b.start as usize;
        for (&sample, &input) in data
            .audio_samples(b.units)?
            .iter()
            .zip(&self.source[start..start + b.units])
        {
            assert_eq!(sample, input - self.last);
            self.last = input;
        }
        self.checked.fetch_add(b.units as u64, Relaxed);
        Ok(())
    }
}
struct ReadOriginal {
    source: WaveSource,
    check: Arc<std::sync::Mutex<Vec<f32>>>,
}
impl Source for ReadOriginal {
    fn format(&self) -> Format {
        self.source.format()
    }
    fn read(&mut self, data: &mut Payload, c: &Control) -> Result<Option<Input>> {
        let block = self.source.read(data, c)?;
        if let Some(value) = block {
            self.check
                .lock()
                .unwrap()
                .extend_from_slice(data.audio_samples(value.units)?);
        }
        Ok(block)
    }
}
struct DigestOnly;
impl Sink for DigestOnly {
    fn write(&mut self, _: &Block, _: &Payload, _: &Control) -> Result<()> {
        Ok(())
    }
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [input, output] = args.as_slice() else {
        return Err("usage: continuous-difference INPUT OUTPUT".into());
    };
    let wave = WaveSource::open(input)?;
    let format = wave.format();
    if !matches!(format, Format::Audio { channels: 1, .. }) || wave.remaining() > 1_000_000 {
        return Err("example oracle requires short mono fixture".into());
    }
    let frames = wave.remaining();
    let mut settings = Plan {
        id: RunId::fresh()?,
        origin: Time::ZERO,
        max_units: 127,
        depth: 4,
        byte_budget: 32768,
        expected_units: Some(frames),
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: 0,
        trace_limit: 0,
        trace_stride: 1,
        software_clock: None,
    };
    let dry = Arc::new(std::sync::Mutex::new(Vec::new()));
    let read = ReadOriginal {
        source: wave,
        check: dry.clone(),
    };
    let source_done = launch(settings.clone(), read, vec![], DigestOnly, None)?.join()?;
    assert!(matches!(source_done.end, End::Eos));
    settings.id = settings.id.next_generation()?;
    let checked = Arc::new(AtomicU64::new(0));
    let check = DifferenceCheck {
        last: 0.0,
        source: std::mem::take(&mut *dry.lock().unwrap()),
        checked: checked.clone(),
    };
    let stage = Difference::default();
    let descriptor = stage.capability();
    let file = FloatWav::create(output, format)?;
    let receipt = file.receipt();
    let processed = launch(
        settings,
        WaveSource::open(input)?,
        vec![Box::new(stage)],
        RequiredBranches(check, file),
        None,
    )?
    .join()?;
    assert!(matches!(processed.end, End::Eos));
    assert_eq!(checked.load(Relaxed), frames);
    assert_eq!(processed.progress.delivered, frames);
    println!(
        "PASS {} v{} independently compiled, verified {} samples, SHA-256 {}",
        descriptor.id,
        descriptor.version,
        frames,
        receipt.published().unwrap().sha256_f32le
    );
    Ok(())
}
