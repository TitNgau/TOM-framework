//! Reusable isolated Release Readiness measurements using published TOM APIs.
mod media;
mod model;
mod probe;
mod sdk;

use serde_json::{Value, json};
use std::{
    error::Error,
    hint::black_box,
    io::{self, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HISTORY_RSS_LIMIT: u64 = 384 * 1024 * 1024;
const HISTORY_TIME_LIMIT: Duration = Duration::from_secs(25);

fn ns(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap()
}

fn measured<T>(f: impl FnOnce() -> Result<T>) -> Result<(T, u64)> {
    let start = Instant::now();
    let result = f()?;
    let elapsed = ns(start.elapsed());
    Ok((result, elapsed))
}
fn own_resources() -> Value {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // getrusage fills this process's OS resource structure before it is read.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if code != 0 {
        return Value::Null;
    }
    let u = unsafe { usage.assume_init() };
    let micros = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
    let bytes = if cfg!(target_os = "macos") {
        u.ru_maxrss as u64
    } else {
        u.ru_maxrss as u64 * 1024
    };
    json!({"user_cpu_us":micros(u.ru_utime),"system_cpu_us":micros(u.ru_stime),"peak_rss_bytes":bytes})
}
fn rss() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps RSS");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .expect("live RSS")
        * 1024
}
fn emit(group: &str, case: &str, scale: usize, nanos: Vec<u64>, ops: usize, details: Value) {
    let mut ordered = nanos.clone();
    ordered.sort_unstable();
    let total = ordered.iter().sum::<u64>();
    let mut output = io::stdout().lock();
    let percentile = |pct: usize| {
        ordered
            .get((ordered.len() * pct).div_ceil(100).saturating_sub(1))
            .copied()
    };
    writeln!(output,"{}",json!({
        "benchmark":group,"case":case,"scale":scale,"sample_count":ordered.len(),"elapsed_ns":nanos,
        "median_ns":percentile(50),"p95_ns":percentile(95),"max_ns":ordered.last().copied(),
        "operations":ops,"operations_per_second":if total>0 {Some(ops as f64*1e9/total as f64)}else{None},
        "resources":own_resources(),"detail":details
    })).unwrap();
    output.flush().unwrap();
}

// Batch cheap lookups to amortize timer overhead and prevent deleting the result.
fn batches(n: usize, count: usize, mut operation: impl FnMut(usize)) -> Vec<u64> {
    for i in 0..count.min(128) {
        operation(black_box(i));
    }
    (0..n)
        .map(|_| {
            let start = Instant::now();
            for i in 0..count {
                operation(black_box(i));
            }
            ns(start.elapsed())
        })
        .collect()
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [group, scale, work, trailing @ ..] = args.as_slice() else {
        return Err(
            "usage: tom-rr-a-benchmarks GROUP SCALE ABS_WORK_DIR [PERSISTENCE_ROUND]".into(),
        );
    };
    let work = Path::new(work);
    let scale = scale.parse()?;
    match group.as_str() {
        "core" => model::core(scale),
        "history" => model::history(scale),
        "history-batch" => {
            let [steps, round] = trailing else {
                return Err("history-batch requires the number of edits and a round number".into());
            };
            model::history_batch(scale, steps.parse()?, round.parse()?)
        }
        "persistence" => {
            let [round] = trailing else {
                return Err("persistence requires a round number".into());
            };
            model::persistence(scale, work, round.parse()?, false)
        }
        "persistence-full" => model::persistence(scale, work, 1, true),
        "sdk" => sdk::exercise(work),
        "audio" => media::audio(scale),
        "visual" => media::visual(scale),
        "probe" => probe::exercise(),
        _ => Err("unknown benchmark group".into()),
    }
}
