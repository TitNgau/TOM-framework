use crate::{Cancel, Error, Result};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};

pub struct Scratch(PathBuf);
impl Scratch {
    pub fn new() -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::Backend)?;
        let path =
            std::env::temp_dir().join(format!("tom-media-{:032x}", u128::from_be_bytes(nonce)));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Pipe {
    child: Child,
    stdout: ChildStdout,
    done: bool,
}
impl Pipe {
    pub fn spawn(cmd: &mut Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        Ok(Self {
            child,
            stdout,
            done: false,
        })
    }
    pub fn read(&mut self, dst: &mut [u8], cancel: &Cancel) -> Result<usize> {
        if self.done {
            return Ok(0);
        }
        cancel.check()?;
        let n = self.stdout.read(dst)?;
        if n == 0 {
            self.done = true;
            if !self.child.wait()?.success() {
                return Err(Error::Backend);
            }
        }
        cancel.check()?;
        Ok(n)
    }
    pub fn fill(&mut self, dst: &mut [u8], cancel: &Cancel) -> Result<usize> {
        let mut used = 0;
        while used < dst.len() {
            let n = self.read(&mut dst[used..], cancel)?;
            if n == 0 {
                break;
            }
            used += n;
        }
        Ok(used)
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
pub fn capture(cmd: &mut Command, max: usize, cancel: &Cancel) -> Result<Vec<u8>> {
    cancel.check()?;
    let mut pipe = Pipe::spawn(cmd)?;
    let mut out = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let n = pipe.read(&mut chunk, cancel)?;
        if n == 0 {
            return Ok(out);
        }
        if out.len() + n > max {
            return Err(Error::Limit);
        }
        out.extend_from_slice(&chunk[..n]);
    }
}

/// Publish without taking ownership of an existing destination.
pub fn publish(source: &Path, output: &Path, cancel: &Cancel) -> Result<()> {
    let name = output
        .file_name()
        .ok_or_else(|| Error::Invalid("output path".into()))?;
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| Error::Backend)?;
    let mut tmp = output.with_file_name(format!(".tom-{:032x}-", u128::from_be_bytes(nonce)));
    let mut tmp_name = tmp.file_name().unwrap().to_os_string();
    tmp_name.push(name);
    tmp.set_file_name(tmp_name);
    let mut out = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result = (|| {
        let mut input = fs::File::open(source)?;
        let mut buf = [0u8; 65536];
        loop {
            cancel.check()?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
        }
        out.sync_all()?;
        cancel.check()?;
        fs::hard_link(&tmp, output)?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
