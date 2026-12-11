//! Independent reference consumers for repeatable range access and a different sampling contract.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tom_core::{ObjectRef, Span, Time};
use tom_local::Project;
use tom_sdk::{
    Access, Cancel, Session,
    general::{
        Budget, Canvas, FrameRate, LayerTransform, PixelFormat, Rect, Sampling, Signal, TaskState,
        VisualBackend, VisualBackendInfo, VisualBackendJob, VisualBackendKey, VisualComposition,
        VisualLayer, VisualTiming,
    },
};

const READ: Access = Access::Read;
const EDIT: Access = Access::Full;

fn ranges(session: &Session, key: ObjectRef) -> Result<(), Box<dyn std::error::Error>> {
    let Signal::Visual(signal) = session.media_object(READ, &key)?.signal else {
        return Err("Visual required".into());
    };
    let count = signal.frame_count();
    let size = signal.frame_bytes()? as usize;
    let picks: Vec<_> = (0..24).map(|n| (n * 23 + 11) % count).collect();
    let cancel = Cancel::default();
    let mut block = vec![0; size];
    let start = Instant::now();
    let mut old = Vec::new();
    for &index in &picks {
        session
            .open_media_range(READ, &key, index..index + 1, &cancel)?
            .read_exact(&mut block)?;
        old.push(Sha256::digest(&block));
    }
    let old_ms = start.elapsed().as_secs_f64() * 1_000.0;
    let start = Instant::now();
    let mut lease = session.open_media_lease(READ, &key, &cancel)?;
    let open_ms = start.elapsed().as_secs_f64() * 1_000.0;
    let start = Instant::now();
    let mut verified = Vec::new();
    for &index in &picks {
        let mut slice = lease.read_range(index..index + 1, &cancel)?;
        slice.read_exact(&mut block)?;
        assert_eq!(slice.read(&mut [0])?, 0);
        verified.push(Sha256::digest(&block));
    }
    let leased_ms = start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(old, verified);
    assert!(lease.read_range(count..count + 1, &cancel).is_err());
    let combined = Sha256::digest(verified.concat());
    println!(
        "{}",
        json!({
            "object":key,"range_frames":picks,"frame_bytes":size,"one_shot_verified_bytes":lease.verified_bytes()*picks.len() as u64,
            "lease_verified_bytes":lease.verified_bytes(),"verified_sha256":tom_local::hex_digest(&lease.sha256()),
            "one_shot_total_ms":old_ms,"lease_open_ms":open_ms,"lease_reads_ms":leased_ms,
            "ranges_sha256":format!("{combined:x}"),"out_of_range_rejected":true
        })
    );
    Ok(())
}

/// A small independently defined renderer for an opaque 2x2 checkerboard.
struct Checker;
impl VisualBackend for Checker {
    fn info(&self) -> VisualBackendInfo {
        VisualBackendInfo {
            id: "example.bilinear".into(),
            version: "1".into(),
            sampling: vec![Sampling::Bilinear],
            rotation: tom_sdk::general::RotationSupport::Identity,
        }
    }
    fn run(&self, job: VisualBackendJob<'_>) -> tom_media::Result<tom_core::media::VisualSignal> {
        let [mut input] = <[_; 1]>::try_from(job.inputs)
            .map_err(|_| tom_media::Error::Unsupported("one checker input"))?;
        let expected = Rect {
            x: 0,
            y: 0,
            width: 3,
            height: 3,
        };
        if job.canvas.width != 3
            || job.canvas.height != 3
            || job.canvas.frames != 1
            || input.format.width != 2
            || input.format.height != 2
            || !input.format.boundaries.is_empty()
            || input.format.pixels != PixelFormat::Rgba8
            || input.format.rotation != 0
            || input.transform.target != expected
            || input.transform.crop.is_some()
            || input.transform.rotation_degrees()? != Time::ZERO
            || input.transform.opacity != 255
            || input.transform.sampling != Sampling::Bilinear
            || input.transform.fade != 0
            || input.timing.source != Time::ZERO
            || input.timing.at != Span::new(Time::ZERO, Time::new(1, 1)?)?
        {
            return Err(tom_media::Error::Unsupported("opaque 2x2 checker plan"));
        }
        job.cancel.check()?;
        let mut raw = [0; 16];
        input.data.seek(SeekFrom::Start(0))?;
        input.data.read_exact(&mut raw)?;
        let (pixels, _) = raw.as_chunks::<4>();
        if pixels
            .iter()
            .any(|p| p[3] != 255 || p[..3].iter().any(|&c| c != 0 && c != 255))
        {
            return Err(tom_media::Error::Unsupported(
                "checker expects binary opaque RGB values",
            ));
        }
        for y in [0.0f32, 0.5, 1.0] {
            for x in [0.0f32, 0.5, 1.0] {
                let weights = [(1.0 - x) * (1.0 - y), x * (1.0 - y), (1.0 - x) * y, x * y];
                let mut pixel = [255u8; 4];
                for (c, value) in pixel[..3].iter_mut().enumerate() {
                    let linear: f32 = weights
                        .iter()
                        .enumerate()
                        .map(|(i, w)| *w * f32::from(raw[i * 4 + c]) / 255.0)
                        .sum();
                    let srgb = if linear <= 0.0031308 {
                        12.92 * linear
                    } else {
                        1.055 * linear.powf(1.0 / 2.4) - 0.055
                    };
                    *value = (srgb.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
                }
                job.output.write_all(&pixel)?;
            }
        }
        (job.progress)(1);
        job.canvas.signal()
    }
}

fn wait(session: &Session, name: &str) -> Result<TaskState, Box<dyn std::error::Error>> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let state = session.media_task(EDIT, name)?;
        if state.state != TaskState::Running {
            return Ok(state.state);
        }
        if Instant::now() >= end {
            return Err("renderer did not finish".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn raster(session: &mut Session, key: ObjectRef) -> Result<(), Box<dyn std::error::Error>> {
    let cancel = Cancel::default();
    session.add_visual_backend(Arc::new(Checker))?;
    assert!(
        session
            .visual_backends()
            .iter()
            .any(|info| info.id == "example.bilinear")
    );
    let plan = VisualComposition {
        canvas: Canvas {
            width: 3,
            height: 3,
            rate: FrameRate {
                numerator: 1,
                denominator: 1,
            },
            frames: 1,
            background: [0, 0, 0, 0],
        },
        layers: vec![VisualLayer {
            object: key,
            timing: VisualTiming {
                source: Time::ZERO,
                at: Span::new(Time::ZERO, Time::new(1, 1)?)?,
            },
            transform: LayerTransform {
                target: Rect {
                    x: 0,
                    y: 0,
                    width: 3,
                    height: 3,
                },
                crop: None,
                rotation: 0,
                angle: None,
                sampling: Sampling::Bilinear,
                opacity: 255,
                fade: 0,
            },
        }],
        budget: Budget::default(),
    };
    session.start_visual_composition(EDIT, "nearest-cannot-render", plan.clone())?;
    assert_eq!(wait(session, "nearest-cannot-render")?, TaskState::Failed);
    assert_eq!(
        session.media_task(EDIT, "nearest-cannot-render")?.code,
        Some("unsupported")
    );
    let mut rotated = plan.clone();
    rotated.layers[0].transform.sampling = Sampling::Nearest;
    rotated.layers[0].transform.angle = Some(Time::new(1, 2)?);
    session.start_visual_composition(EDIT, "unsupported-fractional-angle", rotated)?;
    assert_eq!(
        wait(session, "unsupported-fractional-angle")?,
        TaskState::Failed
    );
    assert_eq!(
        session
            .media_task(EDIT, "unsupported-fractional-angle")?
            .code,
        Some("unsupported")
    );
    let info = Checker.info();
    session.start_visual_composition_with_backend(
        EDIT,
        "checker-output",
        plan,
        Some(VisualBackendKey {
            id: info.id,
            version: info.version,
        }),
    )?;
    assert_eq!(wait(session, "checker-output")?, TaskState::Ready);
    let revision = session.project().query().revision();
    let key = session
        .commit_media_task(EDIT, "checker-output", revision)?
        .object;
    let mut data = Vec::new();
    File::open(session.media_read_path(READ, &key)?)?.read_to_end(&mut data)?;
    assert_eq!(&data[16..20], &[188, 188, 188, 255]);
    assert_eq!(
        session
            .open_media_lease(READ, &key, &cancel)?
            .verified_bytes(),
        36
    );
    session.call(EDIT, &json!({"op":"save"}))?;
    println!(
        "{}",
        json!({"object":key,"builtin_rejection":"unsupported","fractional_angle_preserved":"1/2",
        "custom_sampling":"bilinear","center_rgba":&data[16..20]})
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [root, mode, key] = args.as_slice() else {
        return Err("native_closure ROOT (ranges|raster) OBJECT".into());
    };
    let root = Path::new(root);
    let mut session = Session::open(
        Project::open(root.join("project"))?,
        &root.join("resources"),
        root,
        root,
    )?;
    match mode.as_str() {
        "ranges" => ranges(&session, key.parse()?),
        "raster" => raster(&mut session, key.parse()?),
        _ => Err("unknown operation".into()),
    }
}
