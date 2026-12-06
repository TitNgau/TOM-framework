use crate::{Result, batches, emit, measured, ns};
use serde_json::{Value, json};
use std::{
    fs,
    hint::black_box,
    os::unix::fs::PermissionsExt,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use tom_local::Project;
use tom_sdk::{
    Access, Session,
    transport::{self, Tokens},
};

const READ_TOKEN: &str = "rr-a-benchmark-reader-token";
const WRITE_TOKEN: &str = "rr-a-benchmark-editor-token";
const LIGHT_BATCH: usize = 1_000;

fn fixture(path: &Path) -> Result<Vec<i16>> {
    let samples: Vec<i16> = (0..512).map(|i| ((i % 257) - 128) * 16).collect();
    let len = (samples.len() * 2) as u32;
    let mut wave = Vec::new();
    wave.extend(b"RIFF");
    wave.extend((36 + len).to_le_bytes());
    wave.extend(b"WAVEfmt ");
    wave.extend(16u32.to_le_bytes());
    wave.extend(1u16.to_le_bytes());
    wave.extend(1u16.to_le_bytes());
    wave.extend(48_000u32.to_le_bytes());
    wave.extend(96_000u32.to_le_bytes());
    wave.extend(2u16.to_le_bytes());
    wave.extend(16u16.to_le_bytes());
    wave.extend(b"data");
    wave.extend(len.to_le_bytes());
    for sample in &samples {
        wave.extend(sample.to_le_bytes());
    }
    fs::write(path, wave)?;
    Ok(samples)
}

fn session(project: &Path, root: &Path) -> Result<Session> {
    let mut session = Session::open(Project::create(project)?, root, root, root)?;
    let before = session.call(Access::Full, &json!({"op":"revision"}))?;
    session.call(
        Access::Full,
        &json!({"op":"attach","key":["rr-a:audio",1],"file":"source.wav",
        "member":{"stream":0,"channel":0},"expected":before["revision"]}),
    )?;
    Ok(session)
}

pub fn exercise(work: &Path) -> Result<()> {
    let root = work.join("sdk");
    fs::create_dir(&root)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let samples = fixture(&root.join("source.wav"))?;
    let (mut native, native_setup) = measured(|| session(&root.join("native"), &root))?;
    let (served, service_setup) = measured(|| session(&root.join("served"), &root))?;

    let socket = root.join("s");
    let address = socket.clone();
    let start = Instant::now();
    let server = thread::spawn(move || {
        transport::serve(
            &address,
            served,
            &Tokens {
                editor: WRITE_TOKEN.into(),
                reader: READ_TOKEN.into(),
                observer: "rr-a-benchmark-observer-token".into(),
            },
        )
    });
    let setup_limit = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(!server.is_finished() && Instant::now() < setup_limit);
        thread::sleep(Duration::from_millis(1));
    }
    let server_start = ns(start.elapsed());
    emit(
        "BM04",
        "initialization",
        1,
        vec![],
        0,
        json!({"native_session_attach_ns":native_setup,
        "served_session_attach_ns":service_setup,"thread_to_socket_poll_ns":server_start,
        "initialize_repeats":1,"includes_ffprobe":true}),
    );
    let query = json!({"op":"query","kind":"object","key":["rr-a:audio",1]});
    let expected_query = native.call(Access::Read, &query)?;
    assert!(expected_query["audio"].is_object());

    let samples_request = json!({"op":"samples","key":["rr-a:audio",1],"start":10,"end":138});
    let expected_samples = json!({"rate":48000,"samples": &samples[10..138]});
    let call_native = |session: &mut Session, request: &Value, expected: &Value| {
        assert_eq!(&session.call(Access::Read, request).unwrap(), expected);
    };
    let call_ipc = |request: &Value, expected: &Value| {
        let reply = transport::call(&socket, READ_TOKEN, request.clone()).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(&reply["result"], expected);
    };

    let mut native_light = Vec::new();
    let mut ipc_light = Vec::new();
    for _ in 0..3 {
        native_light.extend(batches(1, LIGHT_BATCH, |_| {
            call_native(&mut native, &query, &expected_query)
        }));
        ipc_light.extend(batches(1, LIGHT_BATCH, |_| {
            call_ipc(&query, &expected_query)
        }));
    }
    emit(
        "BM04",
        "rust-object-query",
        LIGHT_BATCH,
        native_light,
        3 * LIGHT_BATCH,
        json!({"validated":true}),
    );
    emit(
        "BM04",
        "ipc-object-query",
        LIGHT_BATCH,
        ipc_light,
        3 * LIGHT_BATCH,
        json!({"validated":true,"unix_connect_per_call":true}),
    );
    let envelope = json!({"protocol":"1","token":READ_TOKEN,"request":query});
    let reply = json!({"ok":true,"result":expected_query});
    let codec = batches(3, LIGHT_BATCH, |_| {
        for value in [&envelope, &reply] {
            let bytes = serde_json::to_vec(value).unwrap();
            let decoded: Value = serde_json::from_slice(black_box(&bytes)).unwrap();
            assert_eq!(&decoded, value);
        }
    });
    emit(
        "BM04",
        "json-encode-decode-control",
        LIGHT_BATCH,
        codec,
        3 * LIGHT_BATCH,
        json!({"validated":true,"request_and_reply":true,"socket_used":false}),
    );
    let mut native_times = Vec::new();
    let mut ipc_times = Vec::new();
    call_native(&mut native, &samples_request, &expected_samples);
    call_ipc(&samples_request, &expected_samples);
    for _ in 0..9 {
        native_times.push(
            measured(|| {
                call_native(&mut native, &samples_request, &expected_samples);
                Ok(())
            })?
            .1,
        );
        ipc_times.push(
            measured(|| {
                call_ipc(&samples_request, &expected_samples);
                Ok(())
            })?
            .1,
        );
    }
    emit(
        "BM04",
        "rust-pcm-read",
        128,
        native_times,
        9,
        json!({"bit_exact":true,"ffmpeg_shared":true}),
    );
    emit(
        "BM04",
        "ipc-pcm-read",
        128,
        ipc_times,
        9,
        json!({"bit_exact":true,"ffmpeg_shared":true}),
    );
    assert_eq!(
        transport::call(&socket, WRITE_TOKEN, json!({"op":"stop"}))?["ok"],
        true
    );
    server.join().expect("server thread")?;
    Ok(())
}
