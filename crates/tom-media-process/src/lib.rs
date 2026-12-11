//! Unix file grants and process-group supervision for local media adapters.
#![cfg(unix)]
use std::{
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command},
    time::Duration,
};

/// Keep the lifeline with the child. Dropping it tells the watchdog the host
/// no longer owns this worker, including after a hard termination of the host.
pub struct Grant {
    pub descriptors: Vec<RawFd>,
    _lifeline: UnixStream,
}

unsafe fn close_except(reader: RawFd, limit: i32) {
    #[cfg(target_os = "macos")]
    {
        // After fork this process has a single thread. Query the descriptors
        // actually inherited instead of walking the host's full RLIMIT_NOFILE.
        let mut table = [libc::proc_fdinfo {
            proc_fd: -1,
            proc_fdtype: 0,
        }; 1024];
        let capacity = std::mem::size_of_val(&table) as libc::c_int;
        let bytes = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                table.as_mut_ptr().cast(),
                capacity,
            )
        };
        if bytes > 0 && bytes < capacity && bytes % libc::PROC_PIDLISTFD_SIZE == 0 {
            for item in &table[..(bytes / libc::PROC_PIDLISTFD_SIZE) as usize] {
                if item.proc_fd != reader {
                    unsafe { libc::close(item.proc_fd) };
                }
            }
            return;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let before = reader == 0
            || unsafe { libc::syscall(libc::SYS_close_range, 0u32, (reader - 1) as u32, 0u32) }
                == 0;
        let after =
            unsafe { libc::syscall(libc::SYS_close_range, (reader as u32) + 1, u32::MAX, 0u32) }
                == 0;
        if before && after {
            return;
        }
    }
    for fd in 0..limit {
        if fd != reader {
            unsafe { libc::close(fd) };
        }
    }
}

/// The watchdog runs only post-fork and uses direct Unix descriptor/process
/// operations. The encoder process is the group leader during its lifetime.
unsafe fn watch_host(reader: RawFd, leader: libc::pid_t, fd_limit: i32) -> ! {
    unsafe { close_except(reader, fd_limit) };
    let mut event = libc::pollfd {
        fd: reader,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let status = unsafe { libc::poll(&mut event, 1, 100) };
        if unsafe { libc::getppid() } != leader {
            unsafe { libc::_exit(0) };
        }
        if status > 0 {
            unsafe { libc::kill(-leader, libc::SIGKILL) };
            unsafe { libc::_exit(0) };
        }
    }
}

/// Assign private, seekable input descriptors without giving the worker source paths.
/// Retain the returned grant while the child is in use.
pub fn grant(command: &mut Command, files: &[File], output_cap: Option<u64>) -> io::Result<Grant> {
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
    let (watch, lifeline) = UnixStream::pair()?;
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let fd_limit = i32::try_from(limit.rlim_cur).map_err(|_| io::ErrorKind::InvalidInput)?;
    command.process_group(0);
    // The child only performs async-signal-safe descriptor and limit operations before exec.
    unsafe {
        command.pre_exec(move || {
            let leader = libc::getpid();
            if libc::getpgrp() != leader {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let watchdog = libc::fork();
            if watchdog < 0 {
                return Err(io::Error::last_os_error());
            }
            if watchdog == 0 {
                watch_host(watch.as_raw_fd(), leader, fd_limit);
            }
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
    Ok(Grant {
        descriptors: (FIRST..upper).collect(),
        _lifeline: lifeline,
    })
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

/// Playback threads request the platform's interactive QoS class where available.
pub fn interactive_thread() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(
                class: libc::c_uint,
                relative: libc::c_int,
            ) -> libc::c_int;
        }
        const USER_INTERACTIVE: libc::c_uint = 0x21;
        // Darwin defines this QoS hint for the calling thread only.
        unsafe { pthread_set_qos_class_self_np(USER_INTERACTIVE, 0) };
    }
}

/// Wait for a local presentation deadline using a non-coalesced clock on Darwin.
pub fn wait_playback_deadline(deadline: std::time::Instant) {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        struct Timebase {
            numer: u32,
            denom: u32,
        }
        unsafe extern "C" {
            fn mach_wait_until(deadline: u64) -> libc::c_int;
            fn mach_absolute_time() -> u64;
            fn mach_timebase_info(base: *mut Timebase) -> libc::c_int;
        }
        let mut base = Timebase { numer: 0, denom: 0 };
        if unsafe { mach_timebase_info(&mut base) } == 0 && base.numer != 0 {
            while let Some(delay) = deadline.checked_duration_since(std::time::Instant::now()) {
                let ticks = (delay.as_nanos() * u128::from(base.denom) / u128::from(base.numer))
                    .min(u128::from(u64::MAX)) as u64;
                if ticks == 0 {
                    return;
                }
                let stop = unsafe { mach_absolute_time() }.saturating_add(ticks);
                if unsafe { mach_wait_until(stop) } != 0 {
                    break;
                }
            }
        }
    }
    if let Some(delay) = deadline.checked_duration_since(std::time::Instant::now()) {
        std::thread::sleep(delay);
    }
}

/// Opening authority-owned metadata must never follow an alias.
pub fn no_follow_flag() -> i32 {
    libc::O_NOFOLLOW
}
