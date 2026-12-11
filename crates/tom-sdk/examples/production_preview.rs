//! Standalone consumer of real RGB surfaces on an independent presentation clock.
#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, File},
        io::{BufWriter, Write},
        path::{Path, PathBuf},
        thread,
        time::{Duration, Instant},
    };
    use tom_sdk::{
        Access, Session,
        production::{FfmpegOriginal, ProductionPolicy, streaming::PreviewChoice},
        production_preview::{PreviewControl, PreviewRequest},
    };

    let values = std::env::args_os().skip(1).collect::<Vec<_>>();
    let [project, reader, evidence] = values.as_slice() else {
        return Err("usage: production_preview FIXTURE_ROOT FRAME_READER EVIDENCE_ROOT".into());
    };
    let project = PathBuf::from(project);
    let evidence = PathBuf::from(evidence);
    fs::create_dir(&evidence)?;
    let keys: Value = serde_json::from_slice(&fs::read(project.join("indexed.json"))?)?;
    let key = |label: &str| keys[label].as_str().ok_or("source Object required");
    let mut session = Session::open(
        tom_local::Project::open(project.join("project"))?,
        &project.join("resources"),
        &project,
        &project,
    )?;
    session.configure_production(
        ProductionPolicy::default(),
        std::sync::Arc::new(FfmpegOriginal::new("ffprobe", "ffprobe-cli-v1")),
        Path::new("ffmpeg").into(),
        Some(PathBuf::from(reader)),
    )?;
    tom_media::production::interactive_thread();
    const FIRST: u64 = 27_000;
    const FRAMES: u64 = 18_000;
    let started = Instant::now();
    let mut preview = session.prepare_preview(
        Access::Read,
        PreviewRequest {
            original: key("picture30.mp4")?.parse()?,
            proxy: Some(key("proxy.mp4")?.parse()?),
            representation: PreviewChoice::Proxy,
            first_frame: FIRST,
            end_frame: FIRST + FRAMES,
        },
    )?;
    while preview.stats()?.buffered < 4 {
        if started.elapsed() > Duration::from_secs(10) {
            return Err("preview did not prepare".into());
        }
        thread::sleep(Duration::from_millis(1));
    }
    let setup_time = started.elapsed();
    let mut custody = BufWriter::new(File::create(evidence.join("rendered-surfaces.jsonl"))?);
    let mut surface = vec![0; 1280 * 720 * 3];
    preview.control(PreviewControl::Play)?;
    let clock = Instant::now();
    let mut consumed = 0;
    let mut late = 0;
    let mut previous = None;
    let mut sample = 0;
    while !preview.stats()?.done {
        if clock.elapsed() > Duration::from_secs(602) {
            return Err("preview exceeded the playback window".into());
        }
        let Some(item) = preview.take_prepared(Duration::from_millis(28))? else {
            tom_media::production::wait_playback_deadline(
                Instant::now() + Duration::from_micros(400),
            );
            continue;
        };
        let target = Duration::from_nanos((item.ordinal - FIRST) * 1_000_000_000 / 30);
        surface.copy_from_slice(&item.frame.rgb24);
        tom_media::production::wait_playback_deadline(clock + target);
        let presented = clock.elapsed();
        let delay = presented.saturating_sub(target);
        let is_late = delay >= Duration::from_nanos(1_000_000_000 / 30);
        if previous.is_some_and(|p| item.ordinal <= p) {
            return Err("preview ordinal repeated".into());
        }
        previous = Some(item.ordinal);
        consumed += 1;
        late += u64::from(is_late);
        sample ^= *surface.get(item.ordinal as usize % surface.len()).unwrap();
        let digest = (item.ordinal % 3000 == 0).then(|| format!("{:x}", Sha256::digest(&surface)));
        serde_json::to_writer(
            &mut custody,
            &json!({
                "ordinal": item.ordinal, "available_late_us":item.lateness.as_micros(),
                "displayed_at_us":presented.as_micros(),"presented_late_us":delay.as_micros(),
                "sha256":digest,
            }),
        )?;
        custody.write_all(b"\n")?;
    }
    custody.flush()?;
    let elapsed = clock.elapsed().as_secs_f64();
    let rate = consumed as f64 / elapsed;
    let status = preview.stats()?;
    let measured = json!({"consumed":consumed, "frames":FRAMES, "elapsed":elapsed,"consumed_fps":rate,
                          "late_at_display":late,"first_ready_ms":setup_time.as_millis(),
                          "server":status,"surface_sample":sample});
    fs::write(
        evidence.join("display-summary.json"),
        serde_json::to_vec_pretty(&measured)?,
    )?;
    println!("{measured}");
    if rate < 29.97 || (FRAMES - consumed + late) * 1000 > FRAMES {
        return Err("preview missed the delivery or lateness threshold".into());
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("the reference preview fixture requires Unix file descriptor grants");
}
