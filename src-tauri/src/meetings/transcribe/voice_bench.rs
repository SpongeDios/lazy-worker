//! How often a word of a public meeting ends under the wrong person, through the whole path: the chunker, the real speech
//! and speaker helpers, the vault, and the end-of-meeting pass. Run it before and after a change to who says what:
//!
//! `LW_VOICES_DIR=<folder> cargo test --manifest-path src-tauri/Cargo.toml the_voices_of_a_meeting -- --ignored --nocapture`
//!
//! The folder holds `<name>.wav` (16 kHz mono, the meeting channel) and `<name>.words.tsv`, one word a line: start and end in
//! seconds, the speaker, the word. The words of the AMI corpus (CC BY 4.0) make one. Nothing of a real meeting of ours goes
//! in the repository, so the folder stays out of it.
//!
//! It plays each meeting whole, with and without names at the same time. A part is no use: six minutes of ES2004a, even those
//! where its four people take turns the most, give the same figures when a named voice takes what the others say. The unit
//! tests of `transcribe` catch that in seconds.

use super::{real_tests::cached, tests::Folder, *};
use crate::{
    meetings::{models::{ModelStore, SPEAKERS}, settings::SpokenLanguage},
    platform::SAMPLE_RATE,
};
use std::{collections::BTreeMap, os::unix::fs::symlink, path::{Path, PathBuf}, time::Instant};

/// How many times faster than speech the audio is played. The writer keeps up at this speed, so the diarizations come when
/// they would in a call of a quarter of the length.
const SPEED: u32 = 4;

struct Word {
    start_ms: u64,
    end_ms: u64,
    speaker: String,
}

fn reference(path: &Path) -> Vec<Word> {
    let seconds = |text: &str| (text.parse::<f64>().unwrap() * 1000.0) as u64;
    std::fs::read_to_string(path).unwrap().lines().map(|line| {
        let mut cells = line.split('\t');
        let mut next = || cells.next().unwrap();
        Word { start_ms: seconds(next()), end_ms: seconds(next()), speaker: next().to_owned() }
    }).collect()
}

/// The words under the wrong person and the words under a line, once each voice stands for the person it shares most words
/// with, one to one.
fn wrong(words: &[Word], lines: &[Segment]) -> (usize, usize, usize) {
    let said: Vec<(&str, Vec<&str>)> = words
        .iter()
        .map(|word| {
            let middle = (word.start_ms + word.end_ms) / 2;
            let over = lines.iter().filter(|line| line.start_ms <= middle && middle < line.end_ms).filter_map(|line| line.speaker.as_deref()).collect();
            (word.speaker.as_str(), over)
        })
        .filter(|(_, over): &(&str, Vec<&str>)| !over.is_empty())
        .collect();
    let mut shared: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for (person, over) in &said {
        for voice in over {
            *shared.entry((person, voice)).or_default() += 1;
        }
    }
    let mut pairs: Vec<_> = shared.into_iter().collect();
    pairs.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut of: BTreeMap<&str, &str> = BTreeMap::new();
    for ((person, voice), _) in pairs {
        if !of.contains_key(voice) && !of.values().any(|taken| *taken == person) {
            of.insert(voice, person);
        }
    }
    let bad = said.iter().filter(|(person, over)| !over.iter().any(|voice| of.get(voice) == Some(person))).count();
    let voices: HashSet<&str> = lines.iter().filter_map(|line| line.speaker.as_deref()).collect();
    (bad, said.len(), voices.len())
}

fn speakers(folder: &Path) -> bool {
    let apps = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Library/Application Support");
    SPEAKERS.iter().all(|item| {
        let from = ["com.rendis.lazyworker.dev", "com.rendis.lazyworker.preview", "com.rendis.lazyworker"].iter().map(|app| apps.join(app).join("models").join(item.file)).find(|from| from.is_file());
        let to = folder.join(item.file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        from.is_some_and(|from| symlink(from, to).is_ok())
    })
}

fn play(store: &Arc<ModelStore>, folder: &Path, audio: &[f32], words: &[Word], confirm: bool) -> (Vec<Segment>, Vec<Segment>) {
    let system = crate::platform::fake::system();
    let vault = Arc::new(Vault::new(folder.join(format!("meetings-{confirm}")), system.secrets, system.verification, system.session_activity));
    vault.unlock(false).unwrap();
    let files = store.clone();
    let transcription = Transcription::new(crate::platform::system().transcriber, vault.clone(), Arc::new(move |settings| files.open_for(settings.transcription_engine, settings.language())));
    let models = store.clone();
    transcription.set_speakers(crate::platform::system().speakers, Arc::new(move || models.open_speakers()));
    transcription.set_settings(Arc::new(|| Settings { spoken_language: SpokenLanguage::En, ..Settings::default() }));
    transcription.set_audio(audio::AudioStore::open(folder.join(format!("audio-{confirm}"))));
    let naming = Naming::new(vault.clone());
    transcription.set_naming(naming.clone());
    let done = Arc::new(Mutex::new((BTreeMap::<u64, Segment>::new(), Vec::<Segment>::new(), false)));
    let (sink, heard) = (done.clone(), naming.clone());
    transcription.set_events(Arc::new(move |event| {
        heard.heard(&event);
        let mut state = sink.lock().unwrap();
        match event {
            Event::Segments { segments, .. } => state.0.extend(segments.into_iter().map(|line| (line.id, line))),
            Event::State { state: "improving", .. } => state.1 = state.0.values().cloned().collect(),
            Event::State { state: "done" | "incomplete", .. } => state.2 = true,
            _ => {}
        }
    }));
    let id = super::tests::meeting(&vault);
    let stream = (transcription.consumer())(&id, Arc::default()).unwrap();
    let step = SAMPLE_RATE as usize / 50;
    let started = Instant::now();
    let mut named: HashSet<String> = HashSet::new();
    for (i, part) in audio.chunks(step).enumerate() {
        thread::sleep((started + Duration::from_millis(i as u64 * 20) / SPEED).saturating_duration_since(Instant::now()));
        stream.send(Signal::Audio(Frame { speaker: Speaker::Others, start_ms: i as u64 * 20, personal: false, samples: part.to_vec() })).unwrap();
        // The person says who each voice is as the meeting goes: whoever that voice has mostly been so far.
        if confirm && i > 0 && i % 6_000 == 0 {
            let lines: Vec<Segment> = done.lock().unwrap().0.values().cloned().collect();
            let mut spoke: BTreeMap<(String, &str), usize> = BTreeMap::new();
            for word in words {
                let middle = (word.start_ms + word.end_ms) / 2;
                for line in lines.iter().filter(|line| line.start_ms <= middle && middle < line.end_ms) {
                    if let Some(voice) = &line.speaker {
                        *spoke.entry((voice.clone(), word.speaker.as_str())).or_default() += 1;
                    }
                }
            }
            let mut best: Vec<_> = spoke.into_iter().filter(|(_, count)| *count >= 40).collect();
            best.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            for ((voice, person), _) in best {
                if !named.contains(person) && !naming.confirmed(&id).contains(&voice) && naming.name(&id, &voice, &format!("Person {person}")).is_ok() {
                    named.insert(person.to_owned());
                }
            }
        }
    }
    stream.send(Signal::Ended { at_ms: audio.len() as u64 * 1000 / SAMPLE_RATE as u64 }).unwrap();
    let waited = Instant::now();
    while !done.lock().unwrap().2 {
        assert!(waited.elapsed() < Duration::from_secs(900), "the transcription did not end");
        thread::sleep(Duration::from_millis(100));
    }
    let live = done.lock().unwrap().1.clone();
    (live, vault.read(&id).unwrap().segments)
}

#[test]
#[ignore = "runs the real models on a public meeting, alone"]
fn the_voices_of_a_meeting() {
    let Some(input) = std::env::var_os("LW_VOICES_DIR").map(PathBuf::from) else {
        eprintln!("skipped: LW_VOICES_DIR is not set");
        return;
    };
    let folder = Folder(crate::test_support::fresh_path("lw-voices"));
    std::fs::create_dir_all(&folder.0).unwrap();
    let Some(store) = cached(&folder.0) else { return };
    if !speakers(&folder.0) {
        eprintln!("skipped: the speaker models are not installed");
        return;
    }
    for entry in std::fs::read_dir(&input).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|kind| kind != "wav") {
            continue;
        }
        let audio = crate::platform::fake::wav_samples(&std::fs::read(&path).unwrap());
        let words = reference(&path.with_extension("words.tsv"));
        let (store, folder, audio, words) = (&store, &folder.0, &audio, &words);
        let played = thread::scope(|scope| {
            [false, true].map(|confirm| scope.spawn(move || play(store, folder, audio, words, confirm))).map(|run| run.join().unwrap())
        });
        for (confirm, (live, last)) in [false, true].into_iter().zip(played) {
            for (what, lines) in [("live", &live), ("final", &last)] {
                let (bad, all, voices) = wrong(words, lines);
                eprintln!("{} names={confirm} {what}: {:.1} % of {all} words under the wrong person, {} lines, {voices} voices", path.file_stem().unwrap().to_string_lossy(), 100.0 * bad as f64 / all.max(1) as f64, lines.len());
            }
        }
    }
}
