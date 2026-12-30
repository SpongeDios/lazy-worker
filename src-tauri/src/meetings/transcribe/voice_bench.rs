//! Run with npm run test:voices. See docs/design/meetings/voice-tests.md.
//! The default replay uses fixed observations. Audio replays run both native helpers, the writer and the final pass.
//! All calls use the real vault and naming with the fake platform's secrets.

mod cases;
mod channels;
mod scan;
mod score;
mod windows;

use super::{attribution::Reference, real_tests::{cached, link_lab, link_model}, tests::Folder, *};
use crate::{
    meetings::{
        models::{NEMOTRON, SPEAKERS, TRACK_FILES},
        screens::tests::{presentation::Presentation, wait_for},
        settings::SpokenLanguage,
        vault::Voices,
    },
    platform::{fake::MeetingAudio, meeting_screen::Layout, Diarizing, Match, Route, SpeakerModels, SAMPLE_RATE, TRANSCRIPTION_MODEL},
    test_support::WAIT_BOUND,
};
use cases::Case;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::{channel as events, Sender},
};
use windows::Window;

fn models(folder: &Path, speech: bool) -> Arc<ModelStore> {
    std::fs::create_dir_all(folder).unwrap();
    let store = if speech {
        cached(folder).expect("install the required voice and speech models first")
    } else {
        ModelStore::new(folder.to_owned())
    };
    let apps = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Library/Application Support");
    let cache = std::env::var_os("LW_MEETING_TEST_SPEAKERS").map(PathBuf::from);
    for item in SPEAKERS {
        let from = if let Some(cache) = &cache {
            cache.join(item.file.strip_prefix("speakers/").unwrap())
        } else {
            ["com.rendis.lazyworker.dev", "com.rendis.lazyworker.preview", "com.rendis.lazyworker"]
                .iter()
                .map(|app| apps.join(app).join("models").join(item.file))
                .find(|from| from.metadata().is_ok_and(|meta| meta.len() == item.size))
                .unwrap_or_else(|| panic!("install the speaker models first (missing {})", item.file))
        };
        link_model(folder, item, from);
    }
    let extra = std::env::var_os("LW_VOICES_NEMOTRON").map(PathBuf::from);
    if let Some(base) = &extra {
        if full_pass() {
            link_lab(folder, base, &TRACK_FILES);
        } else {
            link_lab(folder, base, &NEMOTRON.iter().collect::<Vec<_>>());
        }
    }
    let opened = store.open_speakers().expect("speaker model hashes");
    assert_eq!(opened.files.len(), SPEAKERS.len() + if extra.is_some() { NEMOTRON.len() } else { 0 });
    if speech {
        assert!(store.open().expect("live models").separator.is_none());
        if full_pass() {
            assert!(store.open_overlap().expect("final pass models").separator.is_some());
        }
    }
    store
}

fn full_pass() -> bool {
    std::env::var_os("LW_VOICES_OVERLAP").is_some()
}

/// Observe the real helper at the port, including errors which otherwise silently select the fallback.
#[derive(Serialize)]
struct PassResult {
    at_ms: u64,
    voices: Result<usize, Code>,
    #[serde(skip)]
    turns: Vec<Turn>,
}

struct Observed(Sender<PassResult>);

impl Speakers for Observed {
    fn open(&self, models: SpeakerModels) -> Result<Box<dyn Diarizing>, Code> {
        let inner = crate::platform::system().speakers.open(models)?;
        Ok(Box::new(Session { inner, samples: 0, report: self.0.clone() }))
    }
}

struct Session {
    inner: Box<dyn Diarizing>,
    samples: usize,
    report: Sender<PassResult>,
}

impl Session {
    fn observed(&self, result: Result<Vec<Turn>, Code>) -> Result<Vec<Turn>, Code> {
        let voices = result.as_ref().map(|turns| turns.iter().map(|turn| turn.speaker).collect::<HashSet<_>>().len()).map_err(|e| *e);
        let turns = result.as_ref().cloned().unwrap_or_default();
        self.report.send(PassResult { at_ms: self.samples as u64 * 1000 / SAMPLE_RATE as u64, voices, turns }).unwrap();
        result
    }
}

impl Diarizing for Session {
    fn listen(&mut self, samples: &[f32]) -> Result<(), Code> {
        self.inner.listen(samples)?;
        self.samples += samples.len();
        Ok(())
    }

    fn refresh(&mut self) -> Result<Vec<Turn>, Code> {
        let result = self.inner.refresh();
        self.observed(result)
    }

    fn diarize(&mut self) -> Result<Vec<Turn>, Code> {
        let result = self.inner.diarize();
        self.observed(result)
    }

    fn who(&mut self, spans: &[(u64, u64)]) -> Result<Vec<Option<Match>>, Code> {
        self.inner.who(spans)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Names {
    Off,
    Suggest,
    Confirm,
    Manual,
}

/// The references only reach this test sink. Observe the samples actually sent
/// to the decoder, excluding the silence it inserts between excerpts.
struct Routing {
    signal: channels::Signal,
    turns: Vec<Turn>,
    digest: Sha256,
    undecided_ms: u64,
}

impl Routing {
    fn new(schedule: &cases::Schedule) -> Self {
        let sources = schedule.sources.iter().map(|file| crate::platform::fake::wav_samples(&std::fs::read(file).unwrap())).collect();
        Self { signal: channels::Signal::new(&schedule.active, sources), turns: Vec::new(), digest: Sha256::new(), undecided_ms: 0 }
    }

    fn observe(&mut self, owner: Option<u32>, start_ms: u64, clip: &[f32]) {
        // Unknown speech has no row in the global permutation. Keep it in
        // the energy denominator and count it separately from missed audio.
        let channel = owner.unwrap_or(u32::MAX);
        self.signal.observe(channel, start_ms, clip);
        self.digest.update(channel.to_le_bytes());
        self.digest.update(start_ms.to_le_bytes());
        self.digest.update((clip.len() as u64).to_le_bytes());
        for (i, frame) in clip.as_chunks::<{ SAMPLE_RATE as usize / 100 }>().0.iter().enumerate() {
            if frame.iter().all(|&x| x == 0.) { continue }
            let Some(speaker) = owner else { self.undecided_ms += 10; continue };
            let start_ms = start_ms + i as u64 * 10;
            if let Some(t) = self.turns.last_mut().filter(|t| t.speaker == speaker && t.end_ms == start_ms) {
                t.end_ms += 10;
            } else {
                self.turns.push(Turn { speaker, start_ms, end_ms: start_ms + 10 });
            }
        }
    }

    fn report(&self, active: &[u32]) -> Value {
        let score = channels::score(active, &self.turns);
        let mut digest = self.digest.clone();
        for t in &self.turns {
            digest.update(t.start_ms.to_le_bytes());
            digest.update(t.end_ms.to_le_bytes());
        }
        json!({"channels": score, "undecided_ms": self.undecided_ms, "signal": self.signal.report(&score), "timeline_sha256": format!("{:x}", digest.finalize())})
    }
}

struct Snapshot {
    input_ms: u64,
    through_ms: u64,
    after_end: bool,
    lines: Vec<Segment>,
    voices: Voices,
}

#[derive(Default)]
struct Record {
    first: BTreeMap<u64, Segment>,
    current: BTreeMap<u64, Segment>,
    before_pass: Option<Voices>,
    // Only the short window cases need the visible text from the first suggestion until stop.
    snapshots: Vec<Snapshot>,
    input_ms: u64,
    ended: bool,
    confirmed: bool,
    unexpected: bool,
    replaced: bool,
}

impl Record {
    fn segments(&mut self, lines: Vec<Segment>) {
        for line in lines {
            self.first.entry(line.id).or_insert_with(|| line.clone());
            self.current.insert(line.id, line);
        }
    }

    fn inspect(&mut self, names: Names, program: &str, naming: &Naming, vault: &Vault, id: &str) {
        if !matches!(names, Names::Suggest | Names::Confirm) || (self.ended && !self.snapshots.is_empty()) {
            return;
        }
        let voices = vault.voices(id).unwrap();
        if self.snapshots.is_empty() {
            let Some((voice, proposal)) = voices.proposals.first_key_value() else { return };
            self.unexpected = proposal.name != windows::HOST || proposal.program != program || proposal.votes != 3;
            if names == Names::Confirm {
                naming.name(id, voice, &proposal.name).unwrap();
                self.confirmed = naming.confirmed(id).contains(voice);
            }
        }
        // The final text can bring all three sightings together for the first time.
        // Keep the stop snapshot separate and score the lines the proposal actually covers.
        let lines = if self.replaced { vault.read(id).unwrap().segments } else { ordered(&self.current) };
        self.snapshots.push(Snapshot {
            input_ms: self.input_ms,
            through_ms: lines.iter().map(|s| s.end_ms).max().unwrap(),
            after_end: self.ended,
            lines,
            voices,
        });
    }
}

fn ordered(map: &BTreeMap<u64, Segment>) -> Vec<Segment> {
    let mut lines: Vec<_> = map.values().cloned().collect();
    lines.sort_by_key(|s| (s.start_ms, s.id));
    lines
}

/// Preserve the old custom-WAV comparison. Every two minutes the simulated attendee names voices after 40 words.
/// Only this explicit manual action uses the answer key. Window runs can only act on a real proposal.
fn manual_names(lines: &[Segment], reference: &[Reference], naming: &Naming, meeting: &str, assigned: &mut BTreeMap<usize, String>) {
    let mut counts = BTreeMap::new();
    for line in lines {
        let Some(voice) = line.speaker.as_deref() else { continue };
        let start = reference.partition_point(|word| word.from_ms < line.start_ms);
        for word in reference[start..].iter().take_while(|word| word.from_ms < line.end_ms) {
            *counts.entry((voice, word.speaker)).or_insert(0) += 1;
        }
    }
    let mut best: Vec<_> = counts.into_iter().filter(|(_, n)| *n >= 40).collect();
    best.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for ((voice, person), _) in best {
        if assigned.contains_key(&person) || naming.confirmed(meeting).contains(voice) {
            continue;
        }
        let name = format!("Guest {}", person + 1);
        naming.name(meeting, voice, &name).expect("manual name");
        assigned.insert(person, name);
    }
}

fn empty_call(folder: &Path) -> Arc<Vault> {
    let fake = crate::platform::fake::system();
    let vault = Arc::new(Vault::new(folder.join("meetings"), fake.secrets, fake.verification, fake.session_activity));
    vault.unlock(false).unwrap();
    vault
}

/// For the synthetic call the recorder owns both the transcript and the shared window. The other audio benchmarks
/// feed the consumer directly to isolate recognition from capture and to keep their old comparison clock.
enum Playback {
    Frames(Sink),
    Meeting(Box<Presentation>, Arc<MeetingAudio>),
}

fn play(
    store: &Arc<ModelStore>,
    case: &Case,
    names: Names,
    window: Option<&Window>,
    speed: u32,
    out: Option<&Path>,
) -> (Value, bool) {
    let folder = Folder(crate::test_support::fresh_path("lw-voice-call"));
    let program = window.map_or("", |w| w.program.as_str());
    let (report, passes) = events();
    let routing = case.schedule.as_ref().filter(|s| !s.sources.is_empty()).map(|s| Arc::new(Mutex::new(Routing::new(s))));
    let record = Arc::new(Mutex::new(Record::default()));
    let (finish, done) = events();
    let used_tracks = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let connect = |vault: &Arc<Vault>| {
        let mut transcription = Transcription::with_models(crate::platform::system().transcriber, vault.clone(), store.clone());
        let hooks = Arc::get_mut(&mut transcription).unwrap();
        hooks.used_tracks = used_tracks.clone();
        if let Some(sink) = routing.clone() {
            hooks.observe_track = Some(Box::new(move |id, at, clip| sink.lock().unwrap().observe(id, at, clip)));
        }
        let models = store.clone();
        transcription.set_speakers(Arc::new(Observed(report)), Arc::new(move || models.open_speakers()));
        let language = case.language;
        transcription.set_settings(Arc::new(move || Settings { spoken_language: language, ..Settings::default() }));
        transcription.set_audio(audio::AudioStore::open(folder.0.join("audio")));
        let naming = Naming::new(vault.clone());
        transcription.set_naming(naming.clone());
        let (sink, heard, saved) = (record.clone(), naming.clone(), vault.clone());
        let source = program.to_owned();
        transcription.set_events(Arc::new(move |event| {
            let mut state = sink.lock().unwrap();
            heard.heard(&event);
            match event {
                Event::Segments { meeting, segments } => {
                    state.segments(segments);
                    state.inspect(names, &source, &heard, &saved, &meeting);
                }
                Event::State { meeting, state: "improving" } => {
                    // A final separation can release a proposal without moving a single line.
                    state.inspect(names, &source, &heard, &saved, &meeting);
                    state.before_pass = Some(saved.voices(&meeting).unwrap());
                }
                Event::Replaced { .. } => state.replaced = true,
                Event::State { meeting, state: "done" | "incomplete" } => {
                    state.inspect(names, &source, &heard, &saved, &meeting);
                    finish.send(()).unwrap();
                }
                _ => {}
            }
        }));
        (naming, transcription.consumer())
    };
    let (vault, id, naming, mut playback) = if let Some(schedule) = &case.schedule {
        let route = Route { headphones: true, personal_microphone: true, ..Route::default() };
        let audio = Arc::new(MeetingAudio::replay(&[], &case.remote, route, 20, 1_000_000_000));
        audio.hold.store(true, Ordering::SeqCst);
        let mut naming = None;
        let layout = window.map_or(Layout::Other, Window::layout);
        let show = Presentation::start(layout, audio.clone(), schedule.sightings[2], schedule.slides, |recorder, vault| {
            let (heard, consumer) = connect(&vault);
            naming = Some(heard);
            recorder.set_consumer(consumer);
        });
        wait_for("the recording to start", || !audio.commands.all().is_empty());
        (show.call.vault.clone(), show.call.meeting.clone(), naming.unwrap(), Playback::Meeting(Box::new(show), audio))
    } else {
        let vault = empty_call(&folder.0);
        let id = tests::meeting(&vault);
        let (naming, consumer) = connect(&vault);
        let stream = consumer(&id, Arc::default()).unwrap();
        (vault, id, naming, Playback::Frames(stream))
    };
    let mut raw = Vec::new();
    let mut identities = BTreeMap::new();
    // In AMI C speaks alone at 396, 400 and 404 s. The controlled mixes show the same tile even during cross-talk.
    let fixed = if case.name.starts_with("ami-") { [5000, 9000, 13_000] } else { [1000, 5000, 9000] };
    let sightings = case.schedule.as_ref().map_or(fixed, |s| s.sightings);
    let started = Instant::now();
    let step = SAMPLE_RATE as usize / 50;
    for (i, part) in case.remote.chunks(step).enumerate() {
        let start_ms = i as u64 * 20;
        // Only playback is paced. Confirm on a real proposal, never on a wall-clock timer or from the answer key.
        thread::sleep((started + Duration::from_millis(start_ms) / speed).saturating_duration_since(Instant::now()));
        if case.name == "silence" && start_ms == 30_000 {
            raw.push(passes.recv_timeout(WAIT_BOUND).expect("the initial refresh on silence"));
        }
        if let Some(window) = window {
            let mut state = record.lock().unwrap();
            state.input_ms = start_ms;
            if let Some(index) = sightings.iter().position(|t| *t == start_ms) {
                // Keep the visible lines and the vote that produces a proposal in the same snapshot.
                window.sight(&naming, &id, start_ms, [0, 6, 7][index]);
                state.inspect(names, program, &naming, &vault, &id);
            }
        }
        if names == Names::Manual && start_ms > 0 && start_ms.is_multiple_of(120_000) {
            let lines = ordered(&record.lock().unwrap().current);
            manual_names(&lines, &case.reference, &naming, &id, &mut identities);
        }
        match &mut playback {
            Playback::Meeting(show, audio) => {
                show.advance(start_ms);
                audio.pass.fetch_add(1, Ordering::SeqCst);
            }
            Playback::Frames(stream) => {
                if !case.microphone.is_empty() {
                    let samples = case.microphone[i * step..i * step + part.len()].to_vec();
                    stream.send(Signal::Audio(Frame { speaker: Speaker::You, start_ms, personal: true, samples })).unwrap();
                }
                stream.send(Signal::Audio(Frame { speaker: Speaker::Others, start_ms, personal: false, samples: part.to_vec() })).unwrap();
            }
        }
    }
    let duration_ms = audio_ms(&case.remote);
    {
        let mut state = record.lock().unwrap();
        state.input_ms = duration_ms;
        state.ended = true;
    }
    match &playback {
        Playback::Meeting(show, audio) => {
            wait_for("the last audio frame", || audio.pass.load(Ordering::SeqCst) == 0);
            show.stop();
        }
        Playback::Frames(stream) => stream.send(Signal::Ended { at_ms: duration_ms }).unwrap(),
    }
    done.recv_timeout(WAIT_BOUND * (1 + duration_ms.div_ceil(30_000) as u32)).expect("the transcription did not end");
    raw.extend(passes.try_iter());
    let state = record.lock().unwrap();
    // A yes must cover exactly the same words after reopening the encrypted store.
    let accepted = vault.read(&id).unwrap();
    let identities_at_close = vault.voices(&id).unwrap();
    vault.lock();
    vault.unlock(false).unwrap();
    let read = vault.read(&id).unwrap();
    let voices = vault.voices(&id).unwrap();
    let learned = vault.voiceprints(None).unwrap().len();
    let restored = read.segments == accepted.segments && voices == identities_at_close;
    let evidence = if let Playback::Meeting(show, _) = playback {
        Some(windows::evidence(show.slides(), out, Some((&case.reference, &voices))))
    } else {
        None
    };
    let mic = !case.microphone.is_empty();
    let ambiguous = matches!(case.name.as_str(), "mix-pair" | "mix-trio");
    let target = window.is_some().then_some(2);
    if let Some(person) = target {
        identities.insert(person, windows::HOST.to_owned());
    }
    let score = |lines: &[Segment], voices: &Voices| score::transcript(&case.reference, lines, voices, &identities, mic);
    let first = score(&ordered(&state.first), &Voices::default());
    let stop = score(&ordered(&state.current), &state.before_pass.clone().unwrap_or_default());
    let last = score(&read.segments, &voices);
    let readings: Vec<_> = state
        .snapshots
        .iter()
        .map(|p| {
            let end = case.reference.partition_point(|w| w.from_ms <= p.through_ms);
            (p, score::transcript(&case.reference[..end], &p.lines, &p.voices, &identities, mic))
        })
        .collect();
    let proposal = readings.first().map(|(_, score)| score);
    // The window shows just one name in these runs. Count distinct people whose recognized words carry it.
    let worst = readings.iter().filter(|(p, _)| !p.after_end).max_by_key(|(_, s)| (s.named_people(), s.labels == 1, s.wrong_name));
    let mut issues = last.problems();
    if !restored {
        issues.push("changed-after-reopen");
    }
    if evidence.as_ref().and_then(|proof| proof["slides"].as_array()).is_some_and(|slides|
        slides.iter().any(|slide| slide["named"] == true && slide["reference_person"].as_u64() != target.map(|id| id as u64)))
    {
        issues.push("wrong-name-on-slide");
    }
    if proposal.is_some_and(|s| s.wrong_name > 0) {
        issues.push("wrong-name-at-proposal");
    }
    if readings.iter().any(|(p, s)| !p.after_end && s.wrong_name > 0) {
        issues.push("wrong-name-live");
    }
    if case.name == "ami-391-476" && state.snapshots.first().is_some_and(|p| p.after_end) {
        issues.push("proposal-only-after-stop");
    }
    if case.name == "silence" && !raw.first().is_some_and(|pass| pass.at_ms == 30_000 && pass.voices == Ok(0)) {
        issues.push("unexpected-silence-refresh");
    }
    if !read.losses.is_empty() || !state.replaced || state.before_pass.is_none() || read.improve_failed {
        issues.push("incomplete-transcript");
    }
    let tracks = used_tracks.load(Ordering::SeqCst);
    let expected_tracks = full_pass() && raw.last().is_some_and(|pass| matches!(pass.voices, Ok(2..)));
    if tracks != expected_tracks {
        issues.push("unexpected-track-pass");
    }
    let mut final_models = BTreeMap::new();
    for line in &read.segments {
        *final_models.entry(line.model.as_deref().unwrap_or("unknown")).or_insert(0_u32) += 1;
    }
    if state.first.values().any(|line| line.model.as_deref() != Some(TRANSCRIPTION_MODEL))
        || final_models.keys().any(|&model| model != TRANSCRIPTION_MODEL)
        || (expected_tracks && final_models.is_empty())
    {
        issues.push("unexpected-engine");
    }
    let mut overlap_ms = None;
    let mut diarization = None;
    let mut routed = None;
    let concurrency = match raw.last() {
        Some(pass) if pass.at_ms == duration_ms && pass.voices.is_ok() => {
            if pass.voices.unwrap() + usize::from(mic) != last.people.len() {
                issues.push("helper-count");
            }
            if let Some(schedule) = &case.schedule {
                overlap_ms = Some(scan::frame_counts(&schedule.activity, &pass.turns));
                diarization = Some(channels::score(&schedule.active, &pass.turns));
                if let Some(sink) = &routing {
                    routed = Some(sink.lock().unwrap().report(&schedule.active));
                }
            }
            Some(scan::concurrency(&case.reference, &pass.turns))
        }
        _ => {
            issues.push("no-final-diarization");
            None
        }
    };
    if state.unexpected {
        issues.push("wrong-proposal");
    }
    if ambiguous && (proposal.is_some() || !voices.proposals.is_empty()) {
        issues.push("proposal-during-overlap");
    }
    if stop.wrong_name > 0 {
        issues.push("wrong-name-at-stop");
    }
    if let Some(person) = target.filter(|_| !ambiguous) {
        if proposal.is_none() {
            issues.push("no-proposal");
        }
        if state.confirmed != (names == Names::Confirm) || voices.names.keys().filter(|id| voices.confirmed(id)).count() != usize::from(state.confirmed) {
            issues.push("confirmation");
        }
        if last.people[&person].named == 0 {
            issues.push("name-lost");
        }
    }
    let through = state.snapshots.first().map(|p| p.through_ms);
    let after_end = state.snapshots.first().map(|p| p.after_end);
    let refreshes: Vec<_> = raw.iter().map(|p| (p.at_ms, p.voices)).collect();
    eprintln!("{} {names:?} {program} raw={refreshes:?} confirmed={}", case.name, state.confirmed);
    if let Some(proposal) = proposal {
        eprintln!("  proposal through {through:?} after_end={after_end:?} {}", proposal.summary());
    }
    let worst_live = worst.map(|(p, s)| {
        eprintln!(
            "  live at {} ms, text through {} ms, people sharing a name {}, labels {}, misnamed words {}",
            p.input_ms,
            p.through_ms,
            s.named_people(),
            s.labels,
            s.wrong_name
        );
        json!({"input_ms": p.input_ms, "through_ms": p.through_ms, "named_people": s.named_people(), "labels": s.labels, "wrong_name": s.wrong_name})
    });
    eprintln!("  first {}\n  stop  {}\n  final {} {issues:?}", first.summary(), stop.summary(), last.summary());
    // Let the separator replay the public two-voice interval the helper actually found.
    // Never export a timeline from a custom recording.
    let pair_turns = raw.last()
        .filter(|pass| names == Names::Off && case.name == "mix-pair" && pass.at_ms == duration_ms && pass.voices.is_ok())
        .map(|pass| pass.turns.iter().map(|t| (t.start_ms, t.end_ms, t.speaker)).collect::<Vec<_>>());
    (
        json!({"case": case.name, "names": names, "platform": window.map(|w| &w.program), "source": window.map(Window::source), "evidence": evidence, "duration_ms": duration_ms, "raw": raw, "concurrency": concurrency, "proposed_through_ms": through,
        "overlap_ms": overlap_ms, "diarization": diarization, "routed": routed, "pair_turns_ms": pair_turns, "proposal_input_ms": state.snapshots.first().map(|p| p.input_ms), "proposal_after_end": after_end, "proposal": proposal, "worst_live": worst_live,
        "confirmed": state.confirmed, "tracks": tracks, "final_models": final_models, "learned": learned, "reopened": restored, "manual_actions": (names == Names::Manual).then_some(identities.len()), "first": first, "stop": stop, "final": last, "issues": issues}),
        issues.is_empty(),
    )
}

#[test]
#[ignore = "strict meeting quality suite, alone: npm run test:voices"]
fn the_voices_of_a_meeting() {
    let input = std::env::var_os("LW_VOICES_DIR").map(PathBuf::from);
    let selection = std::env::var("LW_VOICES_CASE").unwrap_or_else(|_| if input.is_some() { "custom".into() } else { "replay".into() });
    let speed = std::env::var("LW_VOICES_SPEED").map_or(4, |s| s.parse().expect("playback speed"));
    assert!((1..=4).contains(&speed), "speed must be 1–4");
    let out = std::env::var_os("LW_VOICES_OUT").map(PathBuf::from);
    if let Some(path) = &out {
        assert!(!path.exists(), "use a new path for the voice report");
    }
    let mut reports = Vec::new();
    let mut failures = Vec::new();
    let filter = std::env::var("LW_VOICES_PLATFORM").ok();
    let scenarios: Vec<_> = cases::SCENARIOS.iter().copied()
        .filter(|name| selection == "scenarios" || name.split_once('-').is_some_and(|(level, _)| level == selection))
        .collect();
    let scripted = !scenarios.is_empty() || matches!(selection.as_str(), "labels" | "replay" | "share") || cases::recorded(&selection);
    let needs_windows = scripted || matches!(selection.as_str(), "core" | "windows" | "overlap") || cases::suggests(&selection);
    if let Some(program) = filter.as_deref() {
        assert!(matches!(program, "teams" | "meet" | "zoom" | "slack"), "unknown platform");
        assert!(needs_windows, "this case does not use a meeting window");
    }
    let windows = if scripted {
        windows::scripted(filter.as_deref())
    } else if needs_windows {
        windows::load(filter.as_deref())
    } else {
        vec![]
    };
    for (i, window) in windows.iter().enumerate() {
        if matches!(selection.as_str(), "replay" | "core" | "labels") {
            window.replies(&mut reports, &mut failures);
            if selection == "labels" {
                continue;
            }
        }
        let (proposals, issues) = if i == 0 && matches!(selection.as_str(), "replay" | "share" | "core") {
            window.share(out.as_deref(), &mut reports)
        } else {
            let folder = Folder(crate::test_support::fresh_path("lw-voice-call"));
            let vault = empty_call(&folder.0);
            let id = tests::meeting(&vault);
            window.check(&vault, &id, &Naming::new(vault.clone()))
        };
        eprintln!("window {} ({}) {} proposals {issues:?}", window.program, window.source(), proposals.len());
        reports.push(json!({"case": "windows", "platform": window.program, "source": window.source(), "proposals": proposals, "issues": issues}));
        if !issues.is_empty() {
            failures.push(format!("windows/{}", window.program));
        }
    }
    let speech = !matches!(selection.as_str(), "labels" | "replay" | "share" | "windows");
    let playback = speech && !matches!(selection.as_str(), "scan" | "compare");
    if speech {
        reports.push(json!({"case":"speaker-models", "nemotron": std::env::var_os("LW_VOICES_NEMOTRON").is_some()}));
        let folder = Folder(crate::test_support::fresh_path("lw-voice-models"));
        let store = models(&folder.0, playback);
        if selection == "scan" {
            reports.extend(scan::discover(&store));
        } else if selection == "compare" {
            scan::compare(&store, &mut reports, &mut failures);
        } else {
            let scenario_path = |name: &str| out.as_ref().unwrap().with_extension("calls").join(format!("{name}.json"));
            let cases: Vec<_> = match selection.as_str() {
                _ if !scenarios.is_empty() => scenarios.iter().map(|name| cases::synthesized(name, &scenario_path(name), &mut reports)).collect(),
                name if cases::recorded(name) => vec![cases::synthesized(name, out.as_deref().expect("synthetic report path"), &mut reports)],
                "overlap" => cases::OVERLAP.iter().map(|name| cases::load(name)).collect(),
                "core" => cases::CORE.iter().chain(cases::OVERLAP).map(|name| cases::load(name)).collect(),
                "custom" => cases::custom(&input.expect("set LW_VOICES_DIR to a public test directory")),
                name => vec![cases::load(name)],
            };
            eprintln!("Per speaker: correct / matched / reference. First label, at stop, then saved final text.");
            for case in cases {
                let scenario = (!scenarios.is_empty()).then(|| scenario_path(&case.name));
                let mut run = |mode, window: Option<&Window>| {
                    let pictures = scenario.as_deref().or_else(|| out.as_deref().filter(|_| mode == Names::Off));
                    let (report, passed) = play(&store, &case, mode, window, speed, pictures);
                    reports.push(report);
                    if !passed {
                        let source = window.map_or(String::new(), |w| format!("/{}", w.program));
                        failures.push(format!("{}/{mode:?}{source}", case.name));
                    }
                };
                if scenario.is_some() {
                    assert_eq!(windows.len(), 1, "choose one platform for the scenarios");
                    run(Names::Confirm, windows.first());
                    continue;
                }
                run(Names::Off, None);
                if selection == "custom" {
                    run(Names::Manual, None);
                }
                if !cases::suggests(&case.name) {
                    continue;
                }
                for window in &windows {
                    run(Names::Suggest, Some(window));
                    run(Names::Confirm, Some(window));
                }
            }
        }
    }
    assert!(!reports.is_empty(), "no cases ran");
    if let Some(path) = out {
        let result = json!({"engine": playback.then_some(TRANSCRIPTION_MODEL), "speed": playback.then_some(speed), "overlap": full_pass(), "runs": reports, "failed": failures});
        let file = std::fs::File::create_new(path).expect("create voice test report");
        serde_json::to_writer_pretty(file, &result).expect("write voice test report");
    }
    assert!(failures.is_empty(), "speaker quality failures: {}", failures.join(", "));
}
