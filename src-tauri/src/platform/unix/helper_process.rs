//! How a model helper starts on Unix: with an empty environment, and the model files as open descriptors from
//! `FIRST_MODEL_FD` on. It confines itself (`helpers/confined`), or macOS does it by its signature.

use crate::platform::{
    helper_link::{Program, LOAD_FAILED},
    Code, UNSUPPORTED,
};
use meetings_wire::FIRST_MODEL_FD;
use std::{
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

/// On macOS a helper sits next to the app, as the other sidecars do. On Linux the package puts it in the app's folder of
/// `/usr/lib`, because a person never runs it. Only a debug build takes the one of the build script.
fn path(program: &Program) -> Option<PathBuf> {
    let installed = if cfg!(target_os = "linux") {
        PathBuf::from("/usr/lib/lazy-worker").join(program.name)
    } else {
        std::env::current_exe().ok()?.with_file_name(program.name)
    };
    match program.built {
        Some(built) if cfg!(debug_assertions) && (cfg!(target_os = "linux") || !installed.exists()) => Some(built.into()),
        _ => installed.exists().then_some(installed),
    }
}

/// Copies above the numbers that the helper gets, so no copy sits on one of them.
fn dup_above(file: &File, last: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: duplicates a descriptor that the caller holds; the new one is close-on-exec and owned here.
    let copy = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, last) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `copy` is a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// Starts `program` with `files` as its descriptors, in that order.
pub fn start(program: &Program, mode: Option<&str>, files: &[&File]) -> Result<(Process, ChildStdin, ChildStdout), Code> {
    let path = path(program).ok_or(UNSUPPORTED)?;
    let last = FIRST_MODEL_FD + files.len() as RawFd;
    let held = files.iter().map(|file| dup_above(file, last)).collect::<Result<Vec<_>, _>>().map_err(|_| LOAD_FAILED)?;
    let sources: Vec<RawFd> = held.iter().map(AsRawFd::as_raw_fd).collect();
    let mut command = crate::spawn::command(path);
    command.args(mode).env_clear();
    // SAFETY: the closure makes system calls only. `dup2` gives each model its fixed number, without close-on-exec.
    unsafe {
        command.pre_exec(move || {
            for (index, source) in sources.iter().enumerate() {
                if libc::dup2(*source, FIRST_MODEL_FD + index as RawFd) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    piped(command).ok_or(LOAD_FAILED)
}

/// Starts `command` with its input and output as pipes.
fn piped(mut command: Command) -> Option<(Process, ChildStdin, ChildStdout)> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let pipes = child.stdin.take().zip(child.stdout.take());
    let mut process = Process(child);
    let Some((input, output)) = pipes else {
        process.kill();
        return None;
    };
    Some((process, input, output))
}

/// A helper that runs.
pub struct Process(Child);

impl Process {
    pub fn ended(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(Some(_)))
    }

    /// Ends it and waits until it is gone.
    pub fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A program that gives each byte back, for the tests of the link.
#[cfg(test)]
pub fn echoing() -> (Process, ChildStdin, ChildStdout) {
    piped(crate::spawn::command("/bin/cat")).expect("cat starts")
}

/// A program that neither reads nor writes, for the tests of the link.
#[cfg(test)]
pub fn stuck() -> (Process, ChildStdin, ChildStdout) {
    let mut command = crate::spawn::command("/bin/sleep");
    command.arg("600");
    piped(command).expect("sleep starts")
}
