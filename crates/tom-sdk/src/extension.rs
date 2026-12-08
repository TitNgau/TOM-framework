use crate::capability::AnalysisManifest;
use crate::{ComputationContract, Error, Result, protocol};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tom_media::Cancel;
const LIMIT: usize = 1_048_576;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub id: String,
    pub version: String,
    pub implementation: String,
    pub kind: String,
    pub format: String,
    pub max_samples: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computation: Option<ComputationContract>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<AnalysisManifest>,
}
#[derive(Clone)]
pub(crate) struct Extension {
    pub manifest: Manifest,
    executable: PathBuf,
    digest: String,
    pub attempts: Cell<u64>,
}
impl Extension {
    pub fn inspect(executable: PathBuf) -> Result<Self> {
        let expected = digest(&executable)?;
        let manifest: Manifest = serde_json::from_slice(&invoke(&executable, "describe", None)?)?;
        if !protocol::token(&manifest.id)
            || !protocol::token(&manifest.version)
            || !protocol::token(&manifest.implementation)
            || !protocol::token(&manifest.format)
            || !matches!(
                manifest.kind.as_str(),
                "resource" | "operation" | "computation" | "intelligence" | "visual"
            )
            || !(1..=65536).contains(&manifest.max_samples)
            || (manifest.kind == "visual" && manifest.format != "rgba8-srgb")
            || (!matches!(manifest.kind.as_str(), "resource" | "visual")
                && manifest.format != "s16le-mono")
            || (manifest.kind == "computation") != manifest.computation.is_some()
            || manifest
                .analysis
                .as_ref()
                .is_some_and(|m| manifest.kind != "intelligence" || !m.valid())
        {
            return Err(Error::invalid("capability manifest"));
        }
        Ok(Self {
            manifest,
            executable,
            digest: expected,
            attempts: Cell::new(0),
        })
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn call(&self, verb: &str, data: Value) -> Result<Vec<u8>> {
        if digest(&self.executable)? != self.digest {
            return Err(Error::invalid("extension changed after registration"));
        }
        invoke(&self.executable, verb, Some(serde_json::to_vec(&data)?))
    }
    pub fn call_controlled(
        &self,
        verb: &str,
        data: Value,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        if digest(&self.executable)? != self.digest {
            return Err(Error::invalid("extension changed after registration"));
        }
        invoke_controlled(
            &self.executable,
            verb,
            Some(serde_json::to_vec(&data)?),
            timeout,
            cancel,
            Execution::default(),
        )
    }

    pub fn visual(
        &self,
        data: Value,
        cwd: &Path,
        limit: usize,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Vec<u8>> {
        if digest(&self.executable)? != self.digest {
            return Err(Error::invalid("extension changed after registration"));
        }
        invoke_controlled(
            &self.executable,
            "frames",
            Some(serde_json::to_vec(&data)?),
            timeout,
            cancel,
            Execution {
                cwd: Some(cwd),
                limit,
                group: true,
            },
        )
    }
}
fn digest(path: &Path) -> Result<String> {
    let f = File::open(path)?;
    if f.metadata()?.len() > 16 * LIMIT as u64 {
        return Err(Error::invalid("extension size"));
    }
    let mut bytes = Vec::new();
    f.take(16 * LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 16 * LIMIT {
        return Err(Error::invalid("extension size"));
    }
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn invoke(executable: &Path, verb: &str, data: Option<Vec<u8>>) -> Result<Vec<u8>> {
    invoke_controlled(
        executable,
        verb,
        data,
        Duration::from_secs(5),
        &Cancel::default(),
        Execution::default(),
    )
    .map_err(|error| {
        if matches!(error, Error::Timeout) {
            Error::invalid("extension timeout")
        } else {
            error
        }
    })
}

struct Execution<'a> {
    cwd: Option<&'a Path>,
    limit: usize,
    group: bool,
}

impl Default for Execution<'_> {
    fn default() -> Self {
        Self {
            cwd: None,
            limit: LIMIT,
            group: false,
        }
    }
}

fn invoke_controlled(
    executable: &Path,
    verb: &str,
    data: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &Cancel,
    execution: Execution<'_>,
) -> Result<Vec<u8>> {
    cancel.check()?;
    if data.as_ref().is_some_and(|v| v.len() > 4 * LIMIT) {
        return Err(Error::invalid("extension input size"));
    }
    let mut command = Command::new(executable);
    #[cfg(unix)]
    if execution.group {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let cwd = execution
        .cwd
        .or_else(|| executable.parent())
        .ok_or_else(|| Error::invalid("extension directory"))?;
    let mut child = command
        .arg(verb)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let writer = thread::spawn(move || -> io_result::Result<()> {
        if let Some(data) = data {
            input.write_all(&data)?;
        }
        Ok(())
    });
    let output = child.stdout.take().unwrap();
    let (send, recv) = mpsc::channel();
    let limit = execution.limit;
    thread::spawn(move || {
        let mut buffer = Vec::new();
        let result = output.take((limit + 1) as u64).read_to_end(&mut buffer);
        let _ = send.send(result.map(|_| buffer));
    });
    let start = Instant::now();
    let result = (|| {
        let data = loop {
            cancel.check()?;
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            match recv.recv_timeout(Duration::from_millis(5)) {
                Ok(data) => break data?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Error::invalid("extension output reader"));
                }
            }
        };
        if data.len() > limit {
            return Err(Error::invalid("extension output size"));
        }
        let status = loop {
            cancel.check()?;
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            thread::sleep(Duration::from_millis(5));
        };
        if !status.success() {
            return Err(Error::invalid("extension returned failure"));
        }
        Ok(data)
    })();
    if result.is_err() {
        #[cfg(unix)]
        if execution.group {
            let _ = Command::new("/bin/kill")
                .arg("-KILL")
                .arg("--")
                .arg(format!("-{}", child.id()))
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
        drop(writer);
    } else {
        writer
            .join()
            .map_err(|_| Error::invalid("extension input writer"))??;
    }
    result
}
use std::io as io_result;
