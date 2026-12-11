use crate::{Cancel, Error, Result};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::fd::{AsFd, BorrowedFd},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

pub(crate) const POLL: Duration = Duration::from_millis(10);
pub(crate) const ROW_BYTES: usize = 4096;

struct Readable<'a> {
    output: ChildStdout,
    cancel: &'a Cancel,
}
impl Read for Readable<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        while self.cancel.check().is_ok() {
            if tom_media_process::ready(&self.output, POLL)? {
                return self.output.read(dst);
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

pub(crate) struct ChildGuard(Option<Child>);

impl ChildGuard {
    pub(crate) fn new(child: Child) -> Self {
        Self(Some(child))
    }

    pub(crate) fn child(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }

    pub(crate) fn wait(&mut self, cancel: &Cancel) -> Result<()> {
        loop {
            cancel.check()?;
            if let Some(status) = self.child().try_wait()? {
                self.0 = None;
                return if status.success() {
                    Ok(())
                } else {
                    Err(Error::Backend)
                };
            }
            std::thread::sleep(POLL);
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            tom_media_process::stop(child);
        }
    }
}

pub(crate) fn scan(
    mut command: Command,
    file: &File,
    cancel: &Cancel,
    maximum_row: usize,
    mut row: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let grant = tom_media_process::grant(&mut command, &[file.try_clone()?], None)?;
    command.args(["-fd", &grant.descriptors[0].to_string(), "-i", "fd:"]);
    scan_child(command, maximum_row, cancel, &mut row)
}

fn scan_child(
    mut command: Command,
    maximum_row: usize,
    cancel: &Cancel,
    row: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    watch_lines(child, maximum_row, cancel, row)
}

pub(crate) fn watch_lines(
    child: Child,
    maximum_row: usize,
    cancel: &Cancel,
    mut row: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut guard = ChildGuard::new(child);
    let output = guard.child().stdout.take().ok_or(Error::Backend)?;
    let mut reader = BufReader::new(Readable { output, cancel });
    let mut line = Vec::new();
    loop {
        line.clear();
        let next = reader
            .by_ref()
            .take(maximum_row as u64 + 1)
            .read_until(b'\n', &mut line);
        cancel.check()?;
        if next? == 0 {
            break;
        }
        if line.len() > maximum_row {
            return Err(Error::Limit);
        }
        row(&line)?;
    }
    guard.wait(cancel)
}

pub(crate) struct ReaderProcess {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _child: ChildGuard,
    _grant: tom_media_process::Grant,
}

impl ReaderProcess {
    pub(crate) fn start(mut command: Command, file: &File) -> Result<Self> {
        let grant = tom_media_process::grant(&mut command, &[file.try_clone()?], None)?;
        command.arg(grant.descriptors[0].to_string());
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut guard = ChildGuard::new(child);
        let input = guard.child().stdin.take().ok_or(Error::Backend)?;
        let output = guard.child().stdout.take().ok_or(Error::Backend)?;
        Ok(Self {
            input,
            output: BufReader::new(output),
            _child: guard,
            _grant: grant,
        })
    }

    pub(crate) fn order(&mut self, message: &str) -> Result<()> {
        self.input.write_all(message.as_bytes())?;
        Ok(())
    }

    pub(crate) fn reply_line(&mut self, limit: usize, cancel: &Cancel) -> Result<String> {
        let mut line = Vec::new();
        while line.len() < limit {
            let next = self.slice(cancel)?;
            if next.is_empty() {
                return Err(Error::Backend);
            }
            let available = next.len().min(limit - line.len());
            let found = next[..available].iter().position(|&c| c == b'\n');
            let count = found.map_or(available, |n| n + 1);
            line.extend_from_slice(&next[..count]);
            self.output.consume(count);
            if found.is_some() {
                return String::from_utf8(line).map_err(|_| Error::Backend);
            }
        }
        Err(Error::Limit)
    }

    pub(crate) fn bytes(&mut self, mut dst: &mut [u8], cancel: &Cancel) -> Result<()> {
        while !dst.is_empty() {
            cancel.check()?;
            if self.output.buffer().is_empty() && !tom_media_process::ready(self, POLL)? {
                continue;
            }
            // BufReader drains any bytes already buffered with the reply
            // header, then reads the rest directly into the frame allocation.
            let count = self.output.read(dst)?;
            if count == 0 {
                return Err(Error::Backend);
            }
            dst = &mut dst[count..];
        }
        Ok(())
    }

    fn slice(&mut self, cancel: &Cancel) -> Result<&[u8]> {
        while self.output.buffer().is_empty() {
            cancel.check()?;
            if tom_media_process::ready(self, POLL)? {
                break;
            }
        }
        Ok(self.output.fill_buf()?)
    }
}

impl AsFd for ReaderProcess {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.output.get_ref().as_fd()
    }
}
