//! The adapter of `ModelServers` on every system: Ollama's own program (`ollama serve`, from its app or its command line) and LM
//! Studio's command line (`lms server start` and `stop`, https://lmstudio.ai/docs/cli). Every process goes through
//! `spawn::command`, with no input and no output.

use crate::platform::{Code, ModelServer, ModelServers, StartedServer, SERVER_NOT_INSTALLED};
use std::{
    path::PathBuf,
    process::{Child, Stdio},
    sync::Arc,
};

pub fn adapter() -> Arc<dyn ModelServers> {
    Arc::new(Servers)
}

struct Servers;

/// Where Ollama's app and its installers put its program: for every person, and for this one.
#[cfg(target_os = "macos")]
const OLLAMA: &[&str] = &["/Applications/Ollama.app/Contents/Resources/ollama", "/opt/homebrew/bin/ollama", "/usr/local/bin/ollama"];
#[cfg(target_os = "macos")]
const OLLAMA_AT_HOME: &str = "Applications/Ollama.app/Contents/Resources/ollama";
#[cfg(target_os = "linux")]
const OLLAMA: &[&str] = &["/usr/local/bin/ollama", "/usr/bin/ollama"];
#[cfg(target_os = "linux")]
const OLLAMA_AT_HOME: &str = ".local/bin/ollama";
/// Its installer has one place, in the folder of the person (https://docs.ollama.com/windows).
#[cfg(windows)]
const OLLAMA: &[&str] = &[];
#[cfg(windows)]
const OLLAMA_AT_HOME: &str = r"AppData\Local\Programs\Ollama\ollama.exe";

/// LM Studio installs its command line in the person's folder.
#[cfg(unix)]
const LMS_AT_HOME: &str = ".lmstudio/bin/lms";
#[cfg(windows)]
const LMS_AT_HOME: &str = r".lmstudio\bin\lms.exe";

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn ollama() -> Option<PathBuf> {
    let at_home = home().map(|home| home.join(OLLAMA_AT_HOME));
    at_home.into_iter().chain(OLLAMA.iter().map(PathBuf::from)).find(|place| place.is_file())
}

fn lms() -> Option<PathBuf> {
    Some(home()?.join(LMS_AT_HOME)).filter(|place| place.is_file())
}

fn quiet(program: &PathBuf, args: &[&str]) -> std::process::Command {
    let mut command = crate::spawn::command(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

impl ModelServers for Servers {
    fn start(&self, server: ModelServer, port: u16) -> Result<Box<dyn StartedServer>, Code> {
        match server {
            ModelServer::Ollama => {
                let program = ollama().ok_or(SERVER_NOT_INSTALLED)?;
                // `ollama serve` listens where OLLAMA_HOST says (https://docs.ollama.com/faq), so on the person's port.
                let mut command = quiet(&program, &["serve"]);
                command.env("OLLAMA_HOST", format!("127.0.0.1:{port}"));
                let child = command.spawn().map_err(|_| SERVER_NOT_INSTALLED)?;
                Ok(Box::new(OllamaServer(Some(child))))
            }
            ModelServer::LmStudio => {
                let program = lms().ok_or(SERVER_NOT_INSTALLED)?;
                let port = port.to_string();
                let started = quiet(&program, &["server", "start", "--port", &port]).status().map_err(|_| SERVER_NOT_INSTALLED)?;
                if !started.success() {
                    return Err(SERVER_NOT_INSTALLED);
                }
                Ok(Box::new(LmStudioServer(program)))
            }
        }
    }
}

struct OllamaServer(Option<Child>);

impl StartedServer for OllamaServer {
    fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            end(&mut child);
        }
    }
}

/// Ends the server and what it started: on Windows the program that runs a model outlives the server that asked for it.
fn end(child: &mut Child) {
    #[cfg(windows)]
    if let Some(system) = std::env::var_os("SystemRoot") {
        let _ = quiet(&PathBuf::from(system).join(r"System32\taskkill.exe"), &["/PID", &child.id().to_string(), "/T", "/F"]).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct LmStudioServer(PathBuf);

impl StartedServer for LmStudioServer {
    fn stop(&mut self) {
        let _ = quiet(&self.0, &["server", "stop"]).status();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::platform::{system, ProcessId};
    use std::time::{Duration, Instant};

    #[test]
    fn what_the_server_started_ends_with_it() {
        // A program that starts another one and says its number, as Ollama does with the one that runs a model.
        let script = "(Start-Process ping -ArgumentList '-n','60','127.0.0.1' -NoNewWindow -PassThru).Id; [Console]::Out.Flush(); Start-Sleep 60";
        let mut command = crate::spawn::command("powershell");
        let mut child = command.args(["-NoProfile", "-Command", script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut line).unwrap();
        let started = ProcessId(line.trim().parse().unwrap());
        let processes = system().processes;
        assert!(processes.exists(started));
        end(&mut child);
        let asked = Instant::now();
        while processes.exists(started) && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!processes.exists(started));
    }
}
