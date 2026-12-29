//! The programs behind mirrors, which the adapters of each system start: how they are started, asked to end and logged.

use crate::platform::{Code, MirrorEnd, MirrorProcess, MirrorSession, MIRROR_FAILED, MIRROR_IN_USE, MIRROR_LOCKED, MIRROR_NOT_ALLOWED, MIRROR_UNSUPPORTED};
use std::{
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

/// The exit codes of the program behind a mirror, on every system.
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_UNSUPPORTED: i32 = 3;
pub const EXIT_NOT_ALLOWED: i32 = 4;
pub const EXIT_LOCKED: i32 = 5;
pub const EXIT_IN_USE: i32 = 6;
/// How a viewer ended (`MirrorEnd`; `Exit` in `native/mirror/Support.swift`). 0 is a lost connection.
pub const EXIT_CLOSED: i32 = 10;
/// The system shuts down: only the viewer of the Mac hears it.
const EXIT_SYSTEM: i32 = 11;
pub const EXIT_GONE: i32 = 12;

fn end_kind(code: Option<i32>) -> MirrorEnd {
    match code {
        Some(EXIT_CLOSED) => MirrorEnd::Closed,
        Some(EXIT_GONE) => MirrorEnd::Gone,
        Some(EXIT_SYSTEM) => MirrorEnd::System,
        _ => MirrorEnd::Lost,
    }
}

/// Why the helper ended, from its exit code.
fn reason(code: Option<i32>) -> Result<(), Code> {
    match code {
        Some(0) => Ok(()),
        Some(EXIT_UNSUPPORTED) => Err(MIRROR_UNSUPPORTED),
        Some(EXIT_NOT_ALLOWED) => Err(MIRROR_NOT_ALLOWED),
        Some(EXIT_LOCKED) => Err(MIRROR_LOCKED),
        Some(EXIT_IN_USE) => Err(MIRROR_IN_USE),
        _ => Err(MIRROR_FAILED),
    }
}

/// How long the helper has to put things back (held keys, the window) after it is asked to end.
const END_WAIT: Duration = Duration::from_millis(1500);
/// The viewer shows why the other device ended the mirror for a few seconds before it ends: it is given that long.
const VIEW_END_WAIT: Duration = Duration::from_millis(5000);

struct Running {
    child: Child,
    role: &'static str,
    exit: Option<String>,
    ended: MirrorEnd,
    /// What names the window of a viewer in the desktop, a folder that goes once its process has ended.
    shim: Option<PathBuf>,
}

/// The diagnostic lines of the helpers, kept on this device only. They name no window title or content: the
/// helper writes fixed words and numbers.
static LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// The file is closed and a new one started when it passes this.
const LOG_MAX: u64 = 1 << 20;

/// Keeps the lines in this file from now on.
pub fn keep_log(path: PathBuf) {
    let _ = LOG.set(path);
}

/// The private folder of the app where the lines are.
pub fn folder() -> Option<&'static Path> {
    LOG.get()?.parent()
}

/// A number that stays the same for a text on every run.
pub fn stable_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// How long the place of a window that nobody opens is kept.
const PLACE_AGE: Duration = Duration::from_secs(180 * 24 * 60 * 60);

/// The file where the viewer with this title keeps where the person left its window. Its name says nothing of the title.
pub fn place(title: &str) -> Option<PathBuf> {
    let places = folder()?.join("places");
    crate::preferences::prepare(&places).ok()?;
    Some(places.join(format!("{:016x}.json", stable_hash(title))))
}

/// Removes the places of the windows that nobody arranged for `PLACE_AGE`.
pub fn sweep_places(folder: &Path) {
    for entry in std::fs::read_dir(folder.join("places")).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > PLACE_AGE));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Adds one line to the log, keeping it under `LOG_MAX` with one older file beside it.
fn append_line(path: &Path, line: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _guard = LOG_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(directory) = path.parent() {
        if !directory.is_dir() && crate::preferences::prepare(directory).is_err() {
            return;
        }
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= LOG_MAX) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
    let clean: String = line.chars().filter(|c| !c.is_control()).take(400).collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
        let _ = writeln!(file, "{stamp} {clean}");
    }
}

pub fn log_line(text: &str) {
    if let Some(path) = LOG.get() {
        append_line(path, text);
    }
}

/// How an exit status reads in the log.
fn describe(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("code {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        _ => "unknown".to_owned(),
    }
}

impl Running {
    fn record(&mut self, status: std::process::ExitStatus) {
        if self.exit.is_none() {
            let text = describe(status);
            log_line(&format!("{} exit {text}", self.role));
            self.exit = Some(text);
            self.ended = end_kind(status.code());
        }
        self.cleanup_shim();
    }

    fn cleanup_shim(&mut self) {
        if let Some(root) = self.shim.take() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

impl MirrorProcess for Running {
    fn end(&mut self) {
        // It is asked first, so it lets go of held keys and puts the window back; then it is ended for sure.
        let mut by_itself = None;
        if matches!(self.child.try_wait(), Ok(None)) {
            if let Ok(id) = libc::pid_t::try_from(self.child.id()) {
                // SAFETY: `kill` takes plain numbers, and the child is ours and not waited for yet, so the id is its own.
                unsafe { libc::kill(id, libc::SIGTERM) };
            }
            let until = Instant::now() + if self.role == "view" { VIEW_END_WAIT } else { END_WAIT };
            while Instant::now() < until {
                match self.child.try_wait() {
                    Ok(Some(status)) => {
                        by_itself = Some(status);
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
        }
        if by_itself.is_none() && matches!(self.child.try_wait(), Ok(None)) {
            log_line(&format!("{} did not end when asked and was killed", self.role));
        }
        let _ = self.child.kill();
        if let Ok(status) = self.child.wait() {
            self.record(status);
        }
    }

    fn wait(&mut self) -> Result<(), Code> {
        let status = self.child.wait().map_err(|_| MIRROR_FAILED)?;
        self.record(status);
        reason(status.code())
    }

    fn exit(&self) -> Option<String> {
        self.exit.clone()
    }

    fn end_kind(&self) -> MirrorEnd {
        self.ended
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end();
        self.cleanup_shim();
    }
}

/// Copies what the helper says on its error output into the log, line by line, until it ends.
fn keep_lines(role: &'static str, source: std::process::ChildStderr) {
    use std::io::{BufRead, Read};
    let _ = std::thread::Builder::new().name("app-mirror-log".into()).spawn(move || {
        // A line is read up to a bound, so a helper cannot fill memory with one.
        let mut reader = std::io::BufReader::new(source);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.by_ref().take(1024).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => log_line(&format!("{role} {}", String::from_utf8_lossy(&line).trim_end())),
            }
        }
    });
}

/// Starts one end of a mirror: a program that talks over its standard input and output. `shim` goes when it ends.
pub fn start(role: &'static str, executable: PathBuf, arguments: &[&str], shim: Option<PathBuf>) -> Result<MirrorSession, Code> {
    let cleanup = |dir: Option<PathBuf>| {
        if let Some(dir) = dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    };
    let mut child = match crate::spawn::command(executable)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => {
            cleanup(shim);
            return Err(MIRROR_FAILED);
        }
    };
    if let Some(lines) = child.stderr.take() {
        keep_lines(role, lines);
    }
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        cleanup(shim);
        return Err(MIRROR_FAILED);
    };
    Ok(MirrorSession { input: Box::new(input), output: Box::new(output), process: Box::new(Running { child, role, exit: None, ended: MirrorEnd::Lost, shim }) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_code_says_why_the_helper_ended() {
        assert_eq!(reason(Some(0)), Ok(()));
        assert_eq!(reason(Some(EXIT_UNSUPPORTED)), Err(MIRROR_UNSUPPORTED));
        assert_eq!(reason(Some(EXIT_NOT_ALLOWED)), Err(MIRROR_NOT_ALLOWED));
        assert_eq!(reason(Some(EXIT_LOCKED)), Err(MIRROR_LOCKED));
        assert_eq!(reason(Some(EXIT_IN_USE)), Err(MIRROR_IN_USE));
        assert_eq!(reason(Some(1)), Err(MIRROR_FAILED));
        assert_eq!(reason(None), Err(MIRROR_FAILED));
    }

    #[test]
    fn an_exit_code_says_whether_the_window_opens_again() {
        assert_eq!(end_kind(Some(EXIT_CLOSED)), MirrorEnd::Closed);
        assert_eq!(end_kind(Some(EXIT_GONE)), MirrorEnd::Gone);
        assert_eq!(end_kind(Some(EXIT_SYSTEM)), MirrorEnd::System);
        // A window that failed or was killed was closed by nobody either.
        for lost in [Some(0), Some(EXIT_FAILED), None] {
            assert_eq!(end_kind(lost), MirrorEnd::Lost);
        }
    }

    #[test]
    fn only_the_places_of_windows_long_unused_go() {
        let base = std::env::temp_dir().join(format!("mirror-places-{}", std::process::id()));
        let places = base.join("places");
        std::fs::create_dir_all(&places).unwrap();
        let old = std::fs::File::create(places.join("old.json")).unwrap();
        old.set_modified(std::time::SystemTime::now() - PLACE_AGE - Duration::from_secs(60)).unwrap();
        std::fs::write(places.join("new.json"), "[]").unwrap();
        sweep_places(&base);
        assert!(!places.join("old.json").exists() && places.join("new.json").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_log_is_private_and_stays_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("mirror-log-{}", std::process::id()));
        let path = base.join("remote").join("mirror.log");
        append_line(&path, "host first\nline");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(std::fs::read_to_string(&path).unwrap().trim_end().ends_with("host firstline"));
        std::fs::write(&path, vec![b'x'; usize::try_from(LOG_MAX).unwrap()]).unwrap();
        append_line(&path, "host after");
        assert!(path.with_extension("log.old").exists());
        assert!(std::fs::metadata(&path).unwrap().len() < 100);
        std::fs::remove_dir_all(base).unwrap();
    }
}
