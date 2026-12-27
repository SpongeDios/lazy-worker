//! The model helper of Meetings. It runs a speech model (Whisper, Parakeet or Cohere Nano) and the voice models
//! (sherpa-onnx) for the app, with no network (`src/platform/unix/helpers/confined`; on macOS the App Sandbox, `sandbox.entitlements`).
//!
//! - The models arrive as open descriptors 3 (speech), 4 (voice segmentation), 5 (voice embedding) and 6 (voice
//!   activity, Silero). The helper opens no file by name; a path of the form `/dev/fd/N` is how the libraries read a
//!   descriptor. Cohere mode adds its two tokenizers in 7 and 8, and optionally Whisper in 9. Parakeet has its encoder in 3
//!   and its decoder, joiner and tokens in 7, 8 and 9. On Windows no library reads an open handle, so the models arrive as
//!   names in the same order, and they are the only files of the person that the program can open (`confined`).
//! - Only speech reaches the transcriber and voice models: the Silero VAD marks where a chunk is speech, and the rest of the
//!   chunk is silenced before anything reads it. A chunk with no speech is answered with no phrases at all.
//! - Requests come on the standard input and answers go on the standard output, in the frames of `meetings-wire`.
//!   Standard output is moved to a private descriptor first, so nothing a library prints can break a frame.
//! - Each request is decoded independently with the resident models. Audio and model scratch stay in process memory.
//!
//! - Started with the argument `faces`, the helper loads the face detector YuNet (`faces.rs`) from descriptor 3 and answers
//!   picture frames (`PIXELS`) with `Faces` only: the score and the place of each face, never a picture or a name.
//!
//! Local engines for later stages (the summary engine of S5) do not belong in this binary: llama.cpp and whisper.cpp
//! each carry their own copy of ggml, and two copies in one program clash. They are their own helpers over the same
//! `meetings-wire` frames.

#[cfg(target_os = "macos")]
mod cohere;
mod faces;
mod parakeet;
#[cfg_attr(windows, path = "no_whisper.rs")]
mod whisper;
mod words;

use meetings_wire::{
    check_answer, decode_pixels, decode_request, language::Guard, read_frame, write_answer, Answer, Heard, Language, Phrase, Request, Tuning, Voice,
    FIRST_MODEL_FD, PARAKEET_MODE, PIXELS, REQUEST, SAMPLE_RATE,
};
#[cfg(target_os = "macos")]
use meetings_wire::{COHERE_MODE, COHERE_WHISPER_MODE};
use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig, OfflineSpeakerDiarizationSegment,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig, SpeakerEmbeddingExtractor,
    SpeakerEmbeddingExtractorConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};
use std::{
    fs::File,
    io::{self, BufReader},
    thread,
};
use words::Recognition;

/// Whisper wants at least a second of audio; a shorter chunk is padded with silence.
const MIN_SAMPLES: usize = SAMPLE_RATE as usize + 1600;
/// A voice must speak this long for its embedding to mean anything.
const MIN_VOICE_MS: u64 = 800;
/// The audio of one voice that goes to the embedding model. Longer speech adds time, not information.
const MAX_VOICE_SAMPLES: usize = 15 * SAMPLE_RATE as usize;
/// The speech of the person who enrolls their voice is measured in windows of this size, and the average is kept. A last
/// window under the minimum is dropped (a short stretch measures a voice badly).
const ENROLL_WINDOW: usize = 8 * SAMPLE_RATE as usize;
const ENROLL_MIN_WINDOW: usize = 3 * SAMPLE_RATE as usize;
/// The most threads that Parakeet takes, and never over half of the processor: the meeting runs on the same device.
const PARAKEET_THREADS: usize = 4;
/// Silero's settings: the threshold and window are the ones of the sherpa-onnx examples (window 512 at 16 kHz). A pause
/// of 0.3 s ends a stretch of speech, and a stretch under 0.15 s is a click.
const VAD_THRESHOLD: f32 = 0.5;
const VAD_WINDOW: i32 = 512;
const VAD_MIN_SILENCE: f32 = 0.3;
const VAD_MIN_SPEECH: f32 = 0.15;
/// The VAD may hold a whole chunk (30 s at most) while it listens.
const VAD_BUFFER_SECONDS: f32 = 35.0;
/// The audio kept around each stretch of speech, so no word is clipped. Silero reports a start that lags the first
/// sound of a soft word ("Buenos" lost its first syllable with 0.2 s), so more audio stays before than after.
const VAD_PAD_BEFORE: usize = SAMPLE_RATE as usize / 2;
const VAD_PAD_AFTER: usize = SAMPLE_RATE as usize * 3 / 10;

/// sherpa-onnx reads its models by name, and reads the embedding model twice (once to learn its kind). A descriptor
/// opened as `/dev/fd/N` shares its offset, so the second read would start at the end. The voice models are small,
/// public files: each is copied from its descriptor into the private temporary folder of the sandbox, read by name,
/// and removed as soon as the libraries have loaded it. Whisper reads its descriptor once and needs no copy.
#[cfg(target_os = "macos")]
struct Staged(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl Staged {
    fn new(index: i32) -> io::Result<Self> {
        use std::{io::Write, os::{fd::FromRawFd, unix::fs::OpenOptionsExt}};
        let mut folder = [0u8; 1024];
        // SAFETY: fills the buffer with the user temporary folder, which inside the sandbox is the container's.
        let length = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, folder.as_mut_ptr().cast(), folder.len()) };
        if length == 0 || length > folder.len() {
            return Err(io::Error::other("no temporary folder"));
        }
        let folder = std::str::from_utf8(&folder[..length - 1]).map_err(io::Error::other)?;
        let path = std::path::Path::new(folder).join(format!("model-{}-{index}", std::process::id()));
        let mut copy = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        let staged = Self(path);
        // SAFETY: the descriptor belongs to this process and outlives the borrow; `ManuallyDrop` leaves it open.
        let source = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(FIRST_MODEL_FD + index) });
        let mut buffer = vec![0u8; 1 << 20];
        let mut offset = 0u64;
        loop {
            use std::os::unix::fs::FileExt;
            let read = source.read_at(&mut buffer, offset)?;
            if read == 0 {
                break;
            }
            copy.write_all(&buffer[..read])?;
            offset += read as u64;
        }
        Ok(staged)
    }

    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

#[cfg(target_os = "macos")]
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// On Linux `/dev/fd/N` opens the file again, with an offset of its own, so the descriptor is read as it is. On Windows a
/// model has a name of its own.
#[cfg(not(target_os = "macos"))]
struct Staged(String);

#[cfg(not(target_os = "macos"))]
impl Staged {
    fn new(index: i32) -> io::Result<Self> {
        confined::model_name(FIRST_MODEL_FD, index).map(Self).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn path(&self) -> String {
        self.0.clone()
    }
}

struct Engine {
    speech: Speech,
    diarizer: OfflineSpeakerDiarization,
    embedder: SpeakerEmbeddingExtractor,
    activity: VoiceActivityDetector,
}

fn load(mode: Option<&str>) -> Result<Engine, &'static str> {
    fn failed<E>(_: E) -> &'static str {
        "meetingsModelLoadFailed"
    }
    let speech = Speech::load(mode).ok_or("meetingsModelLoadFailed")?;

    let (segmentation, embedding_file, activity_file) = (Staged::new(1).map_err(failed)?, Staged::new(2).map_err(failed)?, Staged::new(3).map_err(failed)?);
    let embedding = SpeakerEmbeddingExtractorConfig { model: Some(embedding_file.path()), num_threads: 2, debug: false, provider: Some("cpu".into()) };
    let diarizer = OfflineSpeakerDiarization::create(&OfflineSpeakerDiarizationConfig {
        segmentation: OfflineSpeakerSegmentationModelConfig {
            pyannote: OfflineSpeakerSegmentationPyannoteModelConfig { model: Some(segmentation.path()), ..Default::default() },
            num_threads: 2,
            debug: false,
            provider: Some("cpu".into()),
        },
        embedding: embedding.clone(),
        clustering: FastClusteringConfig::default(),
        min_duration_on: 0.3,
        min_duration_off: 0.5,
    })
    .ok_or("meetingsModelLoadFailed")?;
    let embedder = SpeakerEmbeddingExtractor::create(&embedding).ok_or("meetingsModelLoadFailed")?;
    let activity = VoiceActivityDetector::create(
        &VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(activity_file.path()),
                threshold: VAD_THRESHOLD,
                min_silence_duration: VAD_MIN_SILENCE,
                min_speech_duration: VAD_MIN_SPEECH,
                window_size: VAD_WINDOW,
                max_speech_duration: meetings_wire::MAX_CHUNK_SECONDS as f32,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        },
        VAD_BUFFER_SECONDS,
    )
    .ok_or("meetingsModelLoadFailed")?;
    Ok(Engine { speech, diarizer, embedder, activity })
}

/// The speech model that answers with its text and the time of each word, beside or in place of Whisper.
enum Worded {
    #[cfg(target_os = "macos")]
    Cohere(cohere::Model),
    Parakeet(parakeet::Model),
}

struct Speech {
    whisper: Option<whisper::Model>,
    worded: Option<Worded>,
    /// The language of the meeting, kept across chunks and channels.
    guard: Guard,
}

enum Transcript {
    Whisper(Vec<Phrase>),
    /// With the language, when it is known.
    Worded(Recognition, Option<String>),
}

impl Transcript {
    fn phrases(self, samples: usize, duration: Option<u64>, turns: &[OfflineSpeakerDiarizationSegment]) -> Vec<Phrase> {
        let speaker = |start, end| voice_of(turns, start, end);
        match self {
            Self::Whisper(mut phrases) => {
                for phrase in &mut phrases {
                    if let Some(duration) = duration {
                        phrase.end_ms = phrase.end_ms.min(duration.max(phrase.start_ms));
                    }
                    phrase.voice = speaker(phrase.start_ms, phrase.end_ms);
                }
                phrases
            }
            Self::Worded(recognition, language) => recognition.phrases(language.as_deref(), samples, (VAD_MIN_SILENCE * 1000.0) as u64, speaker),
        }
    }
}

fn parakeet() -> Option<parakeet::Model> {
    let [encoder, decoder, joiner, tokens] = [0, 4, 5, 6].map(|index| Staged::new(index).ok());
    let files = [encoder?, decoder?, joiner?, tokens?];
    let [encoder, decoder, joiner, tokens] = files.each_ref().map(Staged::path);
    let threads = (thread::available_parallelism().map_or(2, usize::from) / 2).clamp(1, PARAKEET_THREADS);
    parakeet::Model::load(parakeet::Files { encoder, decoder, joiner, tokens }, threads as i32)
}

impl Speech {
    fn load(mode: Option<&str>) -> Option<Self> {
        #[cfg(target_os = "macos")]
        let cohere = || cohere::Model::load(FIRST_MODEL_FD, FIRST_MODEL_FD + 4, FIRST_MODEL_FD + 5).map(Worded::Cohere);
        let (worded, whisper_file) = match mode {
            None => (None, Some(0)),
            #[cfg(target_os = "macos")]
            Some(COHERE_MODE) => (Some(cohere()?), None),
            #[cfg(target_os = "macos")]
            Some(COHERE_WHISPER_MODE) => (Some(cohere()?), Some(6)),
            Some(PARAKEET_MODE) => (Some(Worded::Parakeet(parakeet()?)), None),
            _ => return None,
        };
        let whisper = match whisper_file {
            Some(index) => Some(whisper::Model::load(confined::model_name(FIRST_MODEL_FD, index)?)?),
            None => None,
        };
        Some(Self { whisper, worded, guard: Guard::default() })
    }

    #[cfg(target_os = "macos")]
    fn cohere(&mut self) -> Option<&mut cohere::Model> {
        match &mut self.worded {
            Some(Worded::Cohere(model)) => Some(model),
            _ => None,
        }
    }

    /// Use the same allowed language and hysteresis for Whisper and Cohere. A provisional read never moves the guard.
    fn recognize(&mut self, language: Language, samples: &[f32], seconds: f32, quick: bool, prompt: &str, tuning: Tuning) -> Result<Transcript, &'static str> {
        const FAILED: &str = "meetingsTranscribeFailed";
        let allowed = language.allowed();
        if let (Some(Worded::Parakeet(model)), None) = (&self.worded, &self.whisper) {
            // It takes no language and names none. With one allowed language, that is the one it heard.
            let known = allowed.first().filter(|_| allowed.len() == 1).cloned();
            return model.recognize(samples).map(|heard| Transcript::Worded(heard, known)).ok_or(FAILED);
        }
        let current = self.guard.current().filter(|code| allowed.iter().any(|candidate| candidate == code));
        let chosen = if let Some(code) = current.filter(|_| quick) {
            code.to_owned()
        } else {
            let scores = if allowed.len() > 1 {
                self.whisper.as_mut().ok_or(FAILED)?.language_scores(&allowed, samples)
            } else {
                Vec::new()
            };
            if quick {
                scores.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(code, _)| code).or_else(|| allowed.first().cloned()).ok_or(FAILED)?
            } else {
                self.guard.choose(&allowed, &scores, seconds).ok_or(FAILED)?
            }
        };
        #[cfg(target_os = "macos")]
        if let Some((cohere, code)) = self.cohere().zip(cohere::supported(&chosen)) {
            let recognition = cohere.recognize(&code, samples, quick).ok_or(FAILED)?;
            return Ok(Transcript::Worded(recognition, Some(chosen)));
        }
        self.whisper.as_mut().ok_or(FAILED)?.decode(&chosen, samples, quick, prompt, tuning).map(Transcript::Whisper)
    }
}

/// A provisional reading: the words of the audio so far, in the language of the meeting. It leaves the guard alone, so
/// a guess on a few seconds never moves the language of the meeting. Before the first final chunk sets a language, the
/// best of the allowed ones reads it.
fn provisional(engine: &mut Engine, language: Language, samples: Vec<f32>, prompt: &str) -> Result<Heard, &'static str> {
    let Some((mut samples, offset)) = speech_only(&engine.activity, &samples) else { return Ok(Heard::default()) };
    if samples.len() < MIN_SAMPLES {
        samples.resize(MIN_SAMPLES, 0.0);
    }
    let transcript = engine.speech.recognize(language, &samples, 0.0, true, prompt, Tuning::default())?;
    let mut phrases = transcript.phrases(samples.len(), None, &[]);
    let offset_ms = offset as u64 * 1000 / u64::from(SAMPLE_RATE);
    for phrase in &mut phrases {
        phrase.start_ms += offset_ms;
        phrase.end_ms += offset_ms;
    }
    Ok(Heard { phrases, voices: Vec::new() })
}

fn embed(embedder: &SpeakerEmbeddingExtractor, audio: &[f32]) -> Vec<f32> {
    let Some(stream) = embedder.create_stream() else { return Vec::new() };
    stream.accept_waveform(SAMPLE_RATE as i32, audio);
    stream.input_finished();
    if embedder.is_ready(&stream) { embedder.compute(&stream).unwrap_or_default() } else { Vec::new() }
}

/// The voice that speaks most while a phrase is said, or the nearest one when none does.
fn voice_of(turns: &[OfflineSpeakerDiarizationSegment], start_ms: u64, end_ms: u64) -> Option<u32> {
    let (start, end) = (start_ms as f32 / 1000.0, end_ms as f32 / 1000.0);
    let middle = (start + end) / 2.0;
    turns
        .iter()
        .map(|turn| {
            let overlap = (end.min(turn.end) - start.max(turn.start)).max(0.0);
            let distance = if middle < turn.start { turn.start - middle } else { (middle - turn.end).max(0.0) };
            (turn, overlap, distance)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
        .map(|(turn, _, _)| turn.speaker as u32)
}

/// The speech of a chunk: from the first stretch that the VAD finds to the last, with a little around them, and everything
/// between the stretches that is not speech silenced, so noise does not reach the recognizer.
/// Also where that part starts in the chunk, in samples. None when the chunk holds no speech.
fn speech_only(activity: &VoiceActivityDetector, samples: &[f32]) -> Option<(Vec<f32>, usize)> {
    let spans = speech_spans(activity, samples);
    let (first, last) = (spans.iter().map(|span| span.0).min()?, spans.iter().map(|span| span.1).max()?);
    // Whisper dates a phrase badly after a long silence at the start of its window, so the window starts at the speech.
    let mut kept = vec![0.0; last - first];
    for (from, to) in spans {
        kept[from - first..to - first].copy_from_slice(&samples[from..to]);
    }
    Some((kept, first))
}

/// Where the VAD finds speech: (start, end) in samples, each with its padding.
fn speech_spans(activity: &VoiceActivityDetector, samples: &[f32]) -> Vec<(usize, usize)> {
    activity.reset();
    for block in samples.chunks(VAD_WINDOW as usize * 16) {
        activity.accept_waveform(block);
    }
    activity.flush();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    while let Some(segment) = activity.front() {
        let start = segment.start().max(0) as usize;
        let end = (start + segment.samples().len()).min(samples.len());
        spans.push((start.saturating_sub(VAD_PAD_BEFORE).min(samples.len()), (end + VAD_PAD_AFTER).min(samples.len())));
        activity.pop();
    }
    activity.reset();
    spans
}

/// The voice of the person who read to the microphone: only the speech (the VAD cuts the silences out), in windows of
/// `ENROLL_WINDOW` samples, each measured by the embedding model, and the average of them as one unit vector. A last
/// window under `ENROLL_MIN_WINDOW` is dropped. `speech_ms` is how much speech there was, which the app checks. None when
/// there was none or the model gave nothing.
fn enroll(engine: &Engine, samples: &[f32]) -> Option<Voice> {
    let mut spans = speech_spans(&engine.activity, samples);
    spans.sort_unstable();
    // The padding of two stretches can overlap: each sample counts once.
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (from, to) in spans {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    let speech: Vec<f32> = merged.iter().flat_map(|(from, to)| samples[*from..*to].iter().copied()).collect();
    if speech.is_empty() {
        return None;
    }
    let mut windows: Vec<&[f32]> = speech.chunks(ENROLL_WINDOW).collect();
    if windows.len() > 1 && windows.last().is_some_and(|last| last.len() < ENROLL_MIN_WINDOW) {
        windows.pop();
    }
    let mut sum: Vec<f32> = Vec::new();
    for window in windows {
        let embedding = embed(&engine.embedder, window);
        let length = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        if embedding.is_empty() || length < 1e-6 || embedding.iter().any(|x| !x.is_finite()) {
            continue;
        }
        sum.resize(embedding.len(), 0.0);
        sum.iter_mut().zip(&embedding).for_each(|(total, x)| *total += x / length);
    }
    let length = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
    (length > 1e-6).then(|| Voice { id: 0, speech_ms: speech.len() as u64 * 1000 / u64::from(SAMPLE_RATE), embedding: sum.iter().map(|x| x / length).collect() })
}

fn handle(engine: &mut Engine, language: Language, voices: bool, samples: Vec<f32>, prompt: &str, tuning: Tuning) -> Result<Heard, &'static str> {
    let Some((mut samples, offset)) = speech_only(&engine.activity, &samples) else { return Ok(Heard::default()) };
    let unpadded = samples.len();
    let duration = unpadded as u64 * 1000 / u64::from(SAMPLE_RATE);
    let offset_ms = offset as u64 * 1000 / u64::from(SAMPLE_RATE);
    if samples.len() < MIN_SAMPLES {
        samples.resize(MIN_SAMPLES, 0.0);
    }
    let Engine { speech, diarizer, embedder, .. } = engine;
    let (transcript, separated) = thread::scope(|scope| {
        // The voices run on the processor while the speech model runs on the GPU.
        let voices_job = scope.spawn(|| {
            let engine = EngineRef { diarizer, embedder };
            voices.then(|| separate(&engine, &samples))
        });
        let transcript = speech.recognize(language, &samples, duration as f32 / 1000.0, false, prompt, tuning);
        (transcript, voices_job.join().unwrap_or(None))
    });
    let (turns, voices) = separated.unwrap_or_default();
    let mut phrases = transcript?.phrases(unpadded, Some(duration), &turns);
    // The times so far count from the speech. The answer counts from the start of the chunk.
    for phrase in &mut phrases {
        phrase.start_ms += offset_ms;
        phrase.end_ms += offset_ms;
    }
    Ok(Heard { phrases, voices })
}

struct EngineRef<'a> {
    diarizer: &'a OfflineSpeakerDiarization,
    embedder: &'a SpeakerEmbeddingExtractor,
}

/// The voices of a chunk: who speaks when, and how each sounds.
fn separate(engine: &EngineRef, samples: &[f32]) -> (Vec<OfflineSpeakerDiarizationSegment>, Vec<Voice>) {
    let Some(result) = engine.diarizer.process(samples) else { return (Vec::new(), Vec::new()) };
    let turns = result.sort_by_start_time();
    let mut ids: Vec<i32> = turns.iter().map(|turn| turn.speaker).collect();
    ids.sort_unstable();
    ids.dedup();
    let voices = ids
        .into_iter()
        .map(|id| {
            let mut audio = Vec::new();
            let mut speech_ms = 0;
            for turn in turns.iter().filter(|turn| turn.speaker == id) {
                speech_ms += ((turn.end - turn.start).max(0.0) * 1000.0) as u64;
                let from = ((turn.start.max(0.0) * SAMPLE_RATE as f32) as usize).min(samples.len());
                let to = ((turn.end.max(0.0) * SAMPLE_RATE as f32) as usize).min(samples.len());
                audio.extend_from_slice(&samples[from..to]);
            }
            audio.truncate(MAX_VOICE_SAMPLES);
            let embedding = if speech_ms >= MIN_VOICE_MS { embed(engine.embedder, &audio) } else { Vec::new() };
            Voice { id: id as u32, speech_ms, embedding }
        })
        .collect();
    (turns, voices)
}

/// The face detector helper: one model, one kind of request.
fn faces_main(sandboxed: bool, mut output: File, mut input: BufReader<io::StdinLock<'_>>) {
    use std::io::Read;
    let mut model = Vec::new();
    let loaded = confined::open_model(FIRST_MODEL_FD, 0).and_then(|file| file.take(32 << 20).read_to_end(&mut model)).map_err(|error| error.to_string()).and_then(|_| faces::Detector::load(&model));
    let mut detector = match loaded {
        Ok(detector) => detector,
        Err(_) => {
            let _ = write_answer(&mut output, &Answer::Failed { code: "meetingsModelLoadFailed".into() });
            return;
        }
    };
    if write_answer(&mut output, &Answer::Ready { sandboxed }).is_err() {
        return;
    }
    while let Ok(Some((kind, payload))) = read_frame(&mut input) {
        if kind != PIXELS {
            // A quit is the REQUEST kind; anything else that is not a picture ends the helper as well.
            break;
        }
        let Ok((width, height, rgb)) = decode_pixels(&payload) else { break };
        let reply = match detector.detect(rgb, width as usize, height as usize) {
            Ok(faces) => Answer::Faces { faces },
            Err(_) => Answer::Failed { code: "meetingsEngineFailed".into() },
        };
        if check_answer(&reply).is_err() || write_answer(&mut output, &reply).is_err() {
            break;
        }
    }
}

fn main() {
    let sandboxed = confined::enter(FIRST_MODEL_FD);
    let mut output = confined::take_output();
    let mut input = BufReader::new(io::stdin().lock());
    let mode = std::env::args().nth(1);
    if mode.as_deref() == Some("faces") {
        return faces_main(sandboxed, output, input);
    }
    let mut engine = match load(mode.as_deref()) {
        Ok(engine) => engine,
        Err(code) => {
            let _ = write_answer(&mut output, &Answer::Failed { code: code.into() });
            return;
        }
    };
    if write_answer(&mut output, &Answer::Ready { sandboxed }).is_err() {
        return;
    }
    // Any frame that breaks the rules, and the end of the input, end the helper.
    while let Ok(Some((kind, payload))) = read_frame(&mut input) {
        let decoded = if kind == REQUEST { decode_request(&payload) } else { Err(io::ErrorKind::InvalidData.into()) };
        let Ok((request, samples)) = decoded else {
            break;
        };
        let reply = match request {
            Request::Quit => break,
            Request::Transcribe { language, voices, prompt, tuning } => match handle(&mut engine, language, voices, samples, &prompt, tuning) {
                Ok(heard) => Answer::Heard(heard),
                Err(code) => Answer::Failed { code: code.into() },
            },
            Request::Provisional { language, prompt } => match provisional(&mut engine, language, samples, &prompt) {
                Ok(heard) => Answer::Heard(heard),
                Err(code) => Answer::Failed { code: code.into() },
            },
            Request::Enroll => match enroll(&engine, &samples) {
                Some(voice) => Answer::Heard(Heard { phrases: Vec::new(), voices: vec![voice] }),
                None => Answer::Failed { code: "meetingsTranscribeFailed".into() },
            },
        };
        if check_answer(&reply).is_err() || write_answer(&mut output, &reply).is_err() {
            break;
        }
    }
}
