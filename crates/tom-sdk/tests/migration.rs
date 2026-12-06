#![cfg(unix)]

use serde_json::json;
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
use tom_sdk::{Access, ComputationContract, Error, PcmComparison, Session};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::temp_dir().join(format!(
            "tom-migration-{:032x}",
            u128::from_be_bytes(random)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn public_intelligence_cancellation_timeout_and_invalid_result_leave_authority_intact() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let authority = root.join("authority");
    let mut project = Project::create(&authority).unwrap();
    project.save().unwrap();
    let before = fs::read(authority.join("state.json")).unwrap();
    let executable = root.join("worker");
    fs::write(&executable, r#"#!/bin/sh
if [ "$1" = describe ]; then
    printf '%s\n' '{"id":"demo.test","version":"1","implementation":"1","kind":"intelligence","format":"s16le-mono","max_samples":16}'
else
    request=$(cat)
    case "$request" in
        *invalid*) printf '%s\n' '{"model":"test","text":"bad","segments":[{"start":0,"end":99,"text":"bad"}]}' ;;
        *) printf '%s\n' "$$" > running; exec sleep 4 ;;
    esac
fi
"#).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut sdk = Session::open(project, root, root, root).unwrap();
    sdk.call(Access::Full, &json!({"op":"register","program":"worker"}))
        .unwrap();
    let revision = json!({"op":"revision"});
    let state = sdk.call(Access::Query, &revision).unwrap();
    let mut req = json!({"op":"intelligence","id":"demo.test","version":"1","timeout_ms":3000,
        "pcm":{"rate":16000,"samples":[3,-7]}});
    assert!(matches!(sdk.call(Access::Query, &req), Err(Error::Denied)));
    let running = root.join("running");
    let cancel = Cancel::default();
    let notify = cancel.clone();
    let marker = running.clone();
    let caller = thread::spawn(move || {
        let start = Instant::now();
        while !marker.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "worker did not start"
            );
            thread::sleep(Duration::from_millis(2));
        }
        notify.cancel();
    });
    let err = sdk
        .call_with_cancel(Access::Read, &req, &cancel)
        .unwrap_err();
    caller.join().unwrap();
    assert_eq!(err.code(), "cancelled");
    assert_process_stopped(&running);

    req["timeout_ms"] = json!(250);
    assert!(matches!(sdk.call(Access::Read, &req), Err(Error::Timeout)));
    assert_process_stopped(&running);
    req["parameters"] = json!({"invalid":true});
    assert!(matches!(
        sdk.call(Access::Read, &req),
        Err(Error::Invalid(_))
    ));
    assert_eq!(sdk.call(Access::Query, &revision).unwrap(), state);
    assert_eq!(fs::read(authority.join("state.json")).unwrap(), before);
}

fn assert_process_stopped(marker: &std::path::Path) {
    let pid = fs::read_to_string(marker).unwrap();
    let check = Command::new("ps")
        .args(["-p", pid.trim(), "-o", "pid="])
        .output()
        .unwrap();
    assert!(check.stdout.is_empty(), "worker remained alive");
    fs::remove_file(marker).unwrap();
}

#[test]
fn explicit_computation_contract_checks_exact_or_pcm_tolerance() {
    let exact = ComputationContract::gain();
    assert!(exact.information_loss && exact.verify(&[0, 0], &[0, 0]).is_ok());
    assert!(matches!(
        exact.verify(&[0, 0], &[0, 1]),
        Err(Error::ContractMismatch)
    ));
    let bounded = ComputationContract {
        comparison: PcmComparison::AbsoluteSamples { tolerance: 2 },
        information_loss: false,
    };
    assert!(
        bounded
            .verify(&[-32768, 100, 32767], &[-32766, 101, 32766])
            .is_ok()
    );
    assert!(bounded.verify(&[100], &[97]).is_err());
    assert!(bounded.verify(&[100], &[]).is_err());
}
