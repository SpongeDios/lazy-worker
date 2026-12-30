//! Find failures inside a whole conversation, retaining the same speaker assignment across all windows.
//! Replaying a cut in isolation may produce a different result. Report both contexts separately.
use super::*;
use crate::meetings::transcribe::attribution::optimum;

#[derive(Default, Serialize)]
struct Coverage {
    words: usize,
    correct: usize,
    missed: usize,
    short: usize,
    short_correct: usize,
}

/// At a reference word's midpoint, several speakers may be talking. Each speaker gets credit only for their own label.
fn active_labels(at_ms: u64, turns: &[Turn]) -> Vec<u32> {
    let mut ids: Vec<_> = turns.iter().filter(|turn| turn.start_ms <= at_ms && at_ms < turn.end_ms).map(|turn| turn.speaker).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn activity(words: &[Reference], turns: &[Turn]) -> Vec<Vec<u32>> {
    words.iter().map(|word| active_labels(word.from_ms, turns)).collect()
}

/// Duration for every combination of audible inputs and returned labels, including untranscribed interruptions.
pub fn frame_counts(activity: &[usize], turns: &[Turn]) -> BTreeMap<usize, BTreeMap<usize, usize>> {
    let mut counts = BTreeMap::<_, BTreeMap<_, _>>::new();
    for (frame, &people) in activity.iter().enumerate() {
        let labels = active_labels(frame as u64 * 20 + 10, turns);
        *counts.entry(people).or_default().entry(labels.len()).or_default() += 20;
    }
    counts
}

/// Each row is the annotated number speaking at once. The columns count the helper's simultaneous labels.
/// Work from raw turns, independently of which words the recognizer managed to transcribe.
pub fn concurrency(words: &[Reference], turns: &[Turn]) -> BTreeMap<usize, BTreeMap<usize, usize>> {
    let mut counts = BTreeMap::<usize, BTreeMap<usize, usize>>::new();
    for (word, labels) in words.iter().zip(activity(words, turns)).filter(|(w, _)| w.simultaneous > 0) {
        *counts.entry(word.simultaneous).or_default().entry(labels.len()).or_default() += 1;
    }
    counts
}

fn windows(words: &[Reference], turns: &[Turn], seconds: usize) -> Vec<(usize, usize, Value)> {
    let at = activity(words, turns);
    let mut weights = BTreeMap::new();
    for (word, labels) in words.iter().zip(&at) {
        for label in labels {
            weights.entry(label.to_string()).or_insert([0; 4])[word.speaker] += 1;
        }
    }
    let borrowed = weights.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let (_, best) = optimum(&borrowed);
    let ids = best.map(|key| key.map(|k| k.parse::<u32>().unwrap()));
    let mut results = Vec::new();
    let last = seconds.saturating_sub(30);
    for start in (0..last).step_by(15).chain([last]) {
        let end = start + 30;
        let mut people = BTreeMap::<usize, Coverage>::new();
        let (mut errors, mut extra, mut fewer) = (0, 0, 0);
        for (word, labels) in words.iter().zip(&at) {
            if !(start as u64 * 1000..end as u64 * 1000).contains(&word.from_ms) {
                continue;
            }
            let right = ids[word.speaker].is_some_and(|id| labels.contains(&id));
            // A detector that keeps everyone active gets no credit for a correct count.
            errors += usize::from(!right || labels.len() != word.simultaneous);
            extra += usize::from(labels.len() > word.simultaneous);
            fewer += usize::from(labels.len() < word.simultaneous);
            let counts = people.entry(word.speaker).or_default();
            counts.words += 1;
            counts.correct += usize::from(right);
            counts.missed += usize::from(labels.is_empty());
            counts.short += usize::from(word.short);
            counts.short_correct += usize::from(word.short && right);
        }
        if people.len() < 2 {
            continue;
        }
        let lost = people.values().filter(|p| p.correct == 0).count();
        results.push((
            lost,
            errors,
            json!({"case": format!("ami-{start}-{end}"), "people": people, "lost": lost, "errors": errors,
            "extra_active": extra, "too_few_active": fewer}),
        ));
    }
    results.sort_by_key(|(lost, errors, _)| std::cmp::Reverse((*lost, *errors)));
    results
}

fn diarize(store: &ModelStore, samples: &[f32]) -> Vec<Turn> {
    let mut helper = crate::platform::system().speakers.open(store.open_speakers().unwrap()).expect("speaker helper");
    for chunk in samples.chunks(SAMPLE_RATE as usize) {
        helper.listen(chunk).expect("feed the whole meeting");
    }
    helper.diarize().expect("full-meeting diarization")
}

/// A fresh helper per condition. This isolates the raw count before transcription, naming or label reconciliation.
pub fn compare(store: &ModelStore, reports: &mut Vec<Value>, failures: &mut Vec<String>) {
    let folder = PathBuf::from(std::env::var_os("LW_VOICES_CONTROLS").expect("use npm run test:voices -- compare"));
    for name in ["chaos-es", "chaos-en"] {
        for (condition, suffix) in [("grouped", "-grouped"), ("serial", "-serial"), ("overlap", "")] {
            let wav = std::fs::read(folder.join(format!("{name}{suffix}.wav"))).unwrap();
            let samples = crate::platform::fake::wav_samples(&wav);
            let turns = diarize(store, &samples);
            let labels = turns.iter().map(|turn| turn.speaker).collect::<std::collections::BTreeSet<_>>().len();
            let mut issues = Vec::new();
            if labels != 5 {
                issues.push(if labels < 5 { "too-few-voices" } else { "extra-voices" });
                failures.push(format!("{name}/{condition}"));
            }
            eprintln!("{name} {condition}: {labels} of 5 voices");
            reports.push(json!({"case": name, "condition": condition, "expected": 5, "labels": labels, "issues": issues}));
        }
    }
}

pub fn discover(store: &ModelStore) -> Vec<Value> {
    let case = cases::load("full");
    let turns = diarize(store, &case.remote);
    assert!(!turns.is_empty(), "no speaker turns");
    let found = windows(&case.reference, &turns, case.remote.len().div_ceil(SAMPLE_RATE as usize));
    eprintln!(
        "Discovery only: {} multi-speaker windows, {} lost at least one person. Worst windows in the full recording:",
        found.len(),
        found.iter().filter(|(lost, _, _)| *lost > 0).count()
    );
    for (lost, errors, row) in found.iter().take(8) {
        eprintln!(
            "  {lost} absent, {errors} word times with a wrong label or count. Replay with npm run test:voices -- {}",
            row["case"].as_str().unwrap()
        );
    }
    found.into_iter().map(|(_, _, value)| value).collect()
}

#[test]
fn five_speakers_can_collapse_even_when_the_recognizer_returns_no_words() {
    let turns =
        [Turn { speaker: 7, start_ms: 10, end_ms: 50 }, Turn { speaker: 7, start_ms: 0, end_ms: 40 }, Turn { speaker: 3, start_ms: 30, end_ms: 50 }];
    let counts = frame_counts(&[5, 5, 5, 5], &turns);
    assert_eq!(counts[&5], BTreeMap::from([(0, 40), (1, 20), (2, 20)]));
}

#[test]
fn leaving_every_label_active_is_not_perfect_diarization() {
    let data = br#"[{"speaker":"A","words":[["yes",0.1,0.3]]},{"speaker":"B","words":[["no",1.1,1.3]]}]"#;
    let words = crate::meetings::transcribe::attribution::ami(data, 0, 2);
    let turns = [1, 2, 3, 4].map(|speaker| Turn { speaker, start_ms: 0, end_ms: 30_000 });
    let ranked = windows(&words, &turns, 30);
    assert_eq!(ranked[0].0, 0, "neither participant is missing");
    assert_eq!(ranked[0].1, 2, "both moments have extra voices");
}

#[test]
fn discovery_keeps_a_global_assignment_and_scores_simultaneous_speakers() {
    let mut words = Vec::new();
    for (from_ms, speaker) in [(500, 0), (500, 1), (1500, 0), (2500, 1), (31_000, 0), (32_000, 1)] {
        words.push(Reference {
            word: "yes".into(),
            from_ms,
            to_ms: from_ms,
            speaker,
            short: true,
            ambiguous: false,
            simultaneous: if from_ms == 500 { 2 } else { 1 },
        });
    }
    let turns = [(0, 2000, 7), (0, 1000, 2), (2000, 3000, 2), (30_000, 31_500, 2), (31_500, 33_000, 7)].map(|(start_ms, end_ms, speaker)| Turn {
        start_ms,
        end_ms,
        speaker,
    });
    assert_eq!(concurrency(&words, &turns)[&2][&2], 2);
    let ranked = windows(&words, &turns, 60);
    assert_eq!(ranked[0].0, 2);
    assert_eq!(ranked[0].2["case"], "ami-15-45");
    assert_eq!(ranked.last().unwrap().1, 0);
}
