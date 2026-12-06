#![cfg(unix)]

use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use tom_local::Project;
use tom_media::Cancel;
use tom_sdk::{Access, Session};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn visual_cancellation_reaps_direct_worker_and_child_and_leaves_no_output() {
    let mut id = [0; 16];
    getrandom::fill(&mut id).unwrap();
    let scratch = Scratch(
        std::env::temp_dir().join(format!("tom-f4-abort-{:032x}", u128::from_be_bytes(id))),
    );
    let dir = &scratch.0;
    fs::create_dir(dir).unwrap();
    let script = dir.join("worker");
    fs::write(
        &script,
        r#"#!/bin/sh
if [ "$1" = describe ]; then
    printf '%s\n' '{"id":"test.visual","version":"1","implementation":"1","kind":"visual","format":"rgba8-srgb","max_samples":1}'
else
    cat >/dev/null
    sleep 10 &
    child=$!
    printf '%s\n' "$$" "$child" "$PWD" > "$0.started"
    wait "$child"
fi
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let entry = b"window.tomMount=()=>()=>{}";
    fs::write(dir.join("entry.js"), entry).unwrap();
    let manifest = serde_json::to_vec(&json!({
        "id":"fixture","version":"1","width":1,"height":1,"grid_us":1,"duration_us":2,"engine":"fixture",
        "entry":{"file":"entry.js","sha256":format!("{:x}",Sha256::digest(entry))},"resources":[]
    }))
    .unwrap();
    fs::write(dir.join("component.json"), &manifest).unwrap();
    let project = Project::create(dir.join("authority")).unwrap();
    let mut sdk = Session::open(project, dir, dir, dir).unwrap();
    sdk.call(Access::Full, &json!({"op":"register","program":"worker"}))
        .unwrap();
    let before = sdk.call(Access::Full, &json!({"op":"revision"})).unwrap();
    let cancel = Cancel::default();
    let signal = cancel.clone();
    let marker = dir.join("worker.started");
    let notify = thread::spawn(move || {
        let start = Instant::now();
        loop {
            if let Ok(data) = fs::read_to_string(&marker)
                && data.lines().count() == 3
            {
                signal.cancel();
                return data;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "visual worker did not start"
            );
            thread::sleep(Duration::from_millis(5));
        }
    });
    let result = sdk.call_with_cancel(
        Access::Full,
        &json!({"op":"visual_frames","adapter":{"id":"test.visual","version":"1"},"times":[[0,1]],"timeout_ms":4000,"file":"cancelled.rgba",
            "instance":{"id":"fixture","version":"1","parameters":{},"component":{"file":"component.json","sha256":format!("{:x}",Sha256::digest(manifest))}}}),
        &cancel,
    );
    let data = notify.join().unwrap();
    assert_eq!(result.unwrap_err().code(), "cancelled");
    let rows: Vec<_> = data.lines().collect();
    for pid in &rows[..2] {
        let stat = Command::new("/bin/ps")
            .args(["-p", pid, "-o", "stat="])
            .output()
            .unwrap()
            .stdout;
        let state = std::str::from_utf8(&stat).unwrap().trim();
        assert!(
            state.is_empty() || state.starts_with('Z'),
            "visual child ran after cancel"
        );
    }
    assert!(!PathBuf::from(rows[2]).exists());
    assert!(!dir.join("cancelled.rgba").exists());
    assert_eq!(
        sdk.call(Access::Full, &json!({"op":"revision"})).unwrap(),
        before
    );
}

#[test]
#[ignore = "requires the configured local Chromium and E04 Node dependencies"]
fn real_chromium_is_reaped_when_public_rust_request_is_cancelled() {
    let mut id = [0; 16];
    getrandom::fill(&mut id).unwrap();
    let root = Scratch(
        std::env::temp_dir().join(format!("tom-f4-chrome-{:032x}", u128::from_be_bytes(id))),
    );
    fs::create_dir(&root.0).unwrap();
    let chrome = std::env::var_os("TOM_F4_CHROME").unwrap();
    let engine = Command::new(chrome).arg("--version").output().unwrap();
    let engine = String::from_utf8(engine.stdout).unwrap();
    let version = engine.split_whitespace().last().unwrap();
    let adapter =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extensions/f4/chromium.mjs");
    fs::copy(adapter, root.0.join("chromium.mjs")).unwrap();
    fs::set_permissions(
        root.0.join("chromium.mjs"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let wrapper = root.0.join("registered");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
if [ "$1" = frames ]; then
    pwd -P > "$0.started"
fi
exec "$(dirname "$0")/chromium.mjs" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let entry = b"window.tomMount=()=>()=>new Promise(()=>{})";
    fs::write(root.0.join("entry.js"), entry).unwrap();
    let manifest = serde_json::to_vec(&json!({
        "id":"fixture","version":"1","width":16,"height":16,"grid_us":1,"duration_us":2,
        "engine":format!("Chrome/{version}"),
        "entry":{"file":"entry.js","sha256":format!("{:x}",Sha256::digest(entry))},"resources":[]
    }))
    .unwrap();
    fs::write(root.0.join("component.json"), &manifest).unwrap();
    let project = Project::create(root.0.join("authority")).unwrap();
    let mut sdk = Session::open(project, &root.0, &root.0, &root.0).unwrap();
    sdk.call(
        Access::Full,
        &json!({"op":"register","program":"registered"}),
    )
    .unwrap();
    let cancel = Cancel::default();
    let signal = cancel.clone();
    let marker = root.0.join("registered.started");
    let observer = thread::spawn(move || {
        let start = Instant::now();
        loop {
            if let Ok(work) = fs::read_to_string(&marker) {
                let needle = format!("--user-data-dir={}/chromium-profile", work.trim());
                if let Some(pid) = running_browser(&needle) {
                    signal.cancel();
                    return (work, needle, pid);
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Chromium did not start"
            );
            thread::sleep(Duration::from_millis(30));
        }
    });
    let error = sdk.call_with_cancel(
        Access::Full,
        &json!({"op":"visual_frames","adapter":{"id":"tom.chromium","version":"1"},"times":[[0,1]],"timeout_ms":12000,"file":"cancelled.rgba",
            "instance":{"id":"fixture","version":"1","parameters":{},"component":{"file":"component.json","sha256":format!("{:x}",Sha256::digest(manifest))}}}),
        &cancel,
    ).unwrap_err();
    let (work, needle, pid) = observer.join().unwrap();
    assert_eq!(error.code(), "cancelled");
    let start = Instant::now();
    while running_browser(&needle).is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "Chromium survived cancellation"
        );
        thread::sleep(Duration::from_millis(30));
    }
    assert!(!PathBuf::from(work.trim()).exists());
    assert!(!root.0.join("cancelled.rgba").exists());
    println!("real Chromium pid={pid} cancelled and reaped; no output and scratch removed");
}

fn running_browser(marker: &str) -> Option<u32> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pid=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            if !line.contains(marker) || !line.contains("--remote-debugging-pipe") {
                return None;
            }
            line.split_whitespace().next()?.parse().ok()
        })
}
