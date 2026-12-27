//! The link between the app and one of its model helpers (`src/platform/unix/helpers/models`, `src/platform/unix/helpers/llm`, the speakers helper): its
//! standard input and output, and the limits that keep a stuck helper from stalling the app. How it starts, confined, is
//! the part of each system (`helper_process`).
//!
//! A helper starts with an empty environment and gets the model files that the app opened and checked, and no other. It
//! runs with no network and no other files to open, and says so in its first answer: the app uses no other. No socket, no
//! audio on the disk.
//!
//! A request can be 1.9 MB and a pipe holds 64 KiB, so writing it waits until the helper reads. A helper that hung
//! (a stalled GPU, a stopped process) never reads, and a write on the calling thread would never return. So a thread of
//! its own writes the frames, and the caller waits for the answer for a limited time. When the time passes, or the
//! writer is still busy with the last request, the helper is killed: the blocked write ends with a broken pipe and the
//! session is spent. The caller opens a new one.

use super::{
    helper_process::{self, Process},
    Code,
};
use meetings_wire::{read_frame, ANSWER};
use std::{
    fs::File,
    io::{BufReader, Read, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long a helper gets to end after its quit frame before it is killed.
const END_WAIT: Duration = Duration::from_secs(2);

pub const LOAD_FAILED: Code = "meetingsModelLoadFailed";
/// A helper that runs unconfined could reach the network, so the app never uses it.
const UNSAFE: Code = "meetingsHelperUnsafe";

/// A helper of this app.
pub struct Program {
    pub name: &'static str,
    /// Where the build script left it, so the tests and `cargo run` need no bundle.
    pub built: Option<&'static str>,
}

/// What a helper says and hears.
pub struct Protocol<A> {
    /// Reads the payload of an answer frame. An answer that does not parse ends the link.
    pub parse: fn(&[u8]) -> Option<A>,
    /// Whether the helper runs confined, when the answer is the one of a helper that loaded its models.
    pub ready: fn(&A) -> Option<bool>,
    /// The frame that asks the helper to end.
    pub quit: Vec<u8>,
}

pub struct Link<A: Send + 'static> {
    /// Frames, already encoded, for the writer thread. None once the link ends.
    requests: Option<mpsc::SyncSender<Vec<u8>>>,
    answers: mpsc::Receiver<A>,
    process: Process,
    quit: Vec<u8>,
    spent: bool,
}

impl<A: Send + 'static> Link<A> {
    /// Starts `program` with `files` as its models, in that order, and waits up to `wait` until it loaded them.
    pub fn open(program: &Program, mode: Option<&str>, files: &[&File], wait: Duration, protocol: Protocol<A>) -> Result<Self, Code> {
        let started = helper_process::start(program, mode, files)?;
        let mut link = Self::new(started, protocol.parse, protocol.quit);
        match link.first(wait).as_ref().and_then(protocol.ready) {
            Some(true) => Ok(link),
            Some(false) => Err(UNSAFE),
            None => Err(LOAD_FAILED),
        }
    }

    /// Takes a helper that started, with its input and its output.
    fn new((process, mut input, output): (Process, impl Write + Send + 'static, impl Read + Send + 'static), parse: fn(&[u8]) -> Option<A>, quit: Vec<u8>) -> Self {
        let (requests, queued) = mpsc::sync_channel::<Vec<u8>>(1);
        thread::spawn(move || {
            // The end of the queue (the link ends) closes the pipe, which is how the helper learns to end.
            while let Ok(frame) = queued.recv() {
                if input.write_all(&frame).and_then(|()| input.flush()).is_err() {
                    return;
                }
            }
        });
        let (sender, answers) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Ok(Some((kind, payload))) = read_frame(&mut reader) {
                let Some(answer) = (kind == ANSWER).then(|| parse(&payload)).flatten() else { return };
                if sender.send(answer).is_err() {
                    return;
                }
            }
        });
        Self { requests: Some(requests), answers, process, quit, spent: false }
    }

    /// The first answer of a helper that loads its models, which takes `wait` at most. A helper that is silent is killed.
    fn first(&mut self, wait: Duration) -> Option<A> {
        match self.answers.recv_timeout(wait) {
            Ok(answer) => Some(answer),
            Err(_) => {
                self.kill();
                None
            }
        }
    }

    /// Sends one request frame and waits `wait` for its answer. None when the helper does not answer in time, ends, or
    /// still holds the last request: the helper is then killed and the link is spent.
    pub fn ask(&mut self, frame: Vec<u8>, wait: Duration) -> Option<A> {
        if self.spent {
            return None;
        }
        // A writer that still holds the last frame means the helper stopped reading it.
        if self.requests.as_ref()?.try_send(frame).is_err() {
            self.kill();
            return None;
        }
        match self.answers.recv_timeout(wait) {
            Ok(answer) => Some(answer),
            Err(_) => {
                self.kill();
                None
            }
        }
    }

    fn kill(&mut self) {
        self.spent = true;
        self.requests = None;
        self.process.kill();
    }

    /// Asks the helper to end, and kills it when it does not end in time. Its models and audio go with it.
    fn stop(&mut self) {
        if self.spent {
            return;
        }
        if let Some(requests) = self.requests.take() {
            let _ = requests.try_send(std::mem::take(&mut self.quit));
            // Dropping the queue ends the writer thread once it has written the quit frame.
        }
        let started = Instant::now();
        while started.elapsed() < END_WAIT {
            if self.process.ended() {
                self.spent = true;
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.kill();
    }
}

impl<A: Send + 'static> Drop for Link<A> {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meetings_wire::write_frame;
    fn link(started: (Process, impl Write + Send + 'static, impl Read + Send + 'static)) -> Link<Vec<u8>> {
        Link::new(started, |payload| Some(payload.to_vec()), frame(1, b"quit"))
    }

    fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, kind, payload).unwrap();
        bytes
    }

    #[test]
    fn a_helper_that_answers_gets_its_answer_and_ends_when_asked() {
        // The program gives each frame back, so a frame of the answer kind is its own answer.
        let mut link = link(helper_process::echoing());
        assert_eq!(link.ask(frame(ANSWER, b"one"), Duration::from_secs(20)), Some(b"one".to_vec()));
        assert_eq!(link.ask(frame(ANSWER, b"two"), Duration::from_secs(20)), Some(b"two".to_vec()));
        link.stop();
        assert!(link.spent, "it ended");
    }

    #[test]
    fn a_helper_that_never_reads_cannot_block_the_caller() {
        // The program never reads its input: a request of 2 MB fills the pipe and the write waits for ever.
        let mut link = link(helper_process::stuck());
        let started = Instant::now();
        assert_eq!(link.ask(frame(1, &vec![0u8; 2 << 20]), Duration::from_millis(400)), None);
        assert!(started.elapsed() < Duration::from_secs(5), "the call returned after its wait: {:?}", started.elapsed());
        assert!(link.process.ended(), "the helper was killed");
        // The link is spent: a next request fails at once, and stopping it is harmless.
        let started = Instant::now();
        assert_eq!(link.ask(frame(1, b"x"), Duration::from_secs(60)), None);
        assert!(started.elapsed() < Duration::from_secs(1));
        link.stop();
    }

    #[test]
    fn a_second_request_while_the_writer_is_stuck_kills_the_helper_at_once() {
        let mut link = link(helper_process::stuck());
        // Fills the pipe and the queue without waiting for an answer.
        let requests = link.requests.clone().unwrap();
        requests.send(vec![0u8; 2 << 20]).unwrap();
        requests.send(vec![0u8; 1024]).unwrap();
        let started = Instant::now();
        assert_eq!(link.ask(frame(1, b"x"), Duration::from_secs(60)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(link.spent);
    }

    #[test]
    fn a_helper_that_is_silent_at_the_start_is_killed() {
        let mut link = link(helper_process::stuck());
        assert_eq!(link.first(Duration::from_millis(200)), None);
        assert!(link.process.ended());
    }
}
