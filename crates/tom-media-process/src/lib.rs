//! Unix file grants and process-group supervision for local media adapters.
#![cfg(unix)]
use std::{
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command},
    time::Duration,
};

/// Assign private, seekable input descriptors without giving the worker source paths.
/// The descriptor owners stay alive in the command until it has spawned.
pub fn grant(
    command: &mut Command,
    files: &[File],
    output_cap: Option<u64>,
) -> io::Result<Vec<RawFd>> {
    const FIRST: RawFd = 10;
    let count: RawFd = files
        .len()
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let upper = FIRST
        .checked_add(count)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut mappings = Vec::with_capacity(files.len());
    for (file, target) in files.iter().zip(FIRST..upper) {
        // Above all targets, so consecutive dup2 calls cannot replace each other's input.
        let copy = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, upper) };
        if copy < 0 {
            return Err(io::Error::last_os_error());
        }
        mappings.push((unsafe { OwnedFd::from_raw_fd(copy) }, target));
    }
    command.process_group(0);
    // The child only performs async-signal-safe descriptor and limit operations before exec.
    unsafe {
        command.pre_exec(move || {
            for (source, target) in &mappings {
                if libc::dup2(source.as_raw_fd(), *target) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if let Some(bytes) = output_cap {
                let limit = libc::rlimit {
                    rlim_cur: bytes,
                    rlim_max: bytes,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok((FIRST..upper).collect())
}

/// Kill the process group created for this child while its unreaped PID is still reserved.
pub fn stop(child: &mut Child) {
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.wait();
}

/// Wait for input readiness without blocking the cooperative cancellation loop.
pub fn ready(file: &impl AsFd, wait: Duration) -> io::Result<bool> {
    let mut descriptor = libc::pollfd {
        fd: file.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout = wait.as_millis().min(i32::MAX as u128) as i32;
    let outcome = unsafe { libc::poll(&mut descriptor, 1, timeout) };
    match outcome {
        n if n >= 0 => Ok(n != 0),
        _ => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(error)
            }
        }
    }
}
