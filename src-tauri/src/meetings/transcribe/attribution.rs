//! Shared reference and scoring for the local speech comparison and the speaker regression suite.
//! Identity must never affect word alignment. Speaker numbers themselves mean nothing between runs.

use super::{words, Segment};
use serde::Deserialize;
use std::collections::BTreeMap;

// An app phrase timestamps a span, not its individual words. Allow a small boundary margin in either direction.
const MATCH_MARGIN_MS: u64 = 500;

#[derive(Deserialize)]
struct AmiTurn {
    speaker: String,
    words: Vec<(String, f64, f64)>,
}

/// The time range a word can be in. AMI gives its midpoint, VoxPopuli only the containing utterance.
#[derive(Clone)]
pub struct Reference {
    pub word: String,
    pub from_ms: u64,
    pub to_ms: u64,
    pub speaker: usize,
    pub short: bool,
    /// Number of distinct speakers at the word midpoint, or zero if the annotation cannot tell.
    pub simultaneous: usize,
    /// Someone else said the same word at the same time. The text cannot settle who said it.
    pub ambiguous: bool,
}

impl Reference {
    fn distance(&self, phrase: &Segment) -> u64 {
        phrase.start_ms.saturating_sub(self.to_ms).max(self.from_ms.saturating_sub(phrase.end_ms))
    }
}

pub fn ami(data: &[u8], from: usize, to: usize) -> Vec<Reference> {
    ami_mix(data, &[(from, to, 0)])
}

/// Source start and end, and destination start, in seconds. Keep the actual intervals of the words when mixing.
pub fn ami_mix(data: &[u8], clips: &[(usize, usize, usize)]) -> Vec<Reference> {
    struct Token {
        speaker: usize,
        word: String,
        start: f64,
        end: f64,
        mid: f64,
        short: bool,
    }
    let parsed: Vec<AmiTurn> = serde_json::from_slice(data).expect("AMI speaker turns");
    let mut intervals = Vec::new();
    for &(start, end, offset) in clips {
        let shift = offset as f64 - start as f64;
        for turn in &parsed {
            let speaker = ["A", "B", "C", "D"].iter().position(|id| *id == turn.speaker).expect("known AMI speaker");
            let short = turn.words.len() <= 3 || turn.words.last().unwrap().2 - turn.words[0].1 <= 1.5;
            for (text, a, b) in &turn.words {
                if *a < end as f64 && *b > start as f64 {
                    intervals.extend(words(text).into_iter().map(|word| Token {
                        word,
                        speaker,
                        short,
                        start: a.max(start as f64) + shift,
                        end: b.min(end as f64) + shift,
                        mid: (a + b) / 2.0 + shift,
                    }));
                }
            }
        }
    }
    let mut reference = Vec::new();
    for token in &intervals {
        if !(token.start..token.end).contains(&token.mid) {
            continue;
        }
        let mut active = [false; 4];
        let mut ambiguous = false;
        for other in &intervals {
            if other.start <= token.mid && token.mid < other.end {
                active[other.speaker] = true;
            }
            if token.speaker != other.speaker && token.start < other.end && other.start < token.end && token.word == other.word {
                ambiguous = true;
            }
        }
        let time = (token.mid * 1000.0).round() as u64;
        reference.push(Reference {
            word: token.word.clone(),
            speaker: token.speaker,
            from_ms: time,
            to_ms: time,
            short: token.short,
            simultaneous: active.into_iter().filter(|a| *a).count(),
            ambiguous,
        });
    }
    reference.sort_by_key(|word| word.from_ms);
    reference
}

pub fn align(reference: &[Reference], segments: &[Segment]) -> Vec<Option<usize>> {
    let hypothesis: Vec<_> =
        segments.iter().enumerate().flat_map(|(index, segment)| words(&segment.text).into_iter().map(move |word| (word, index))).collect();
    ordered(reference, segments, &hypothesis, None)
}

pub fn ordered(reference: &[Reference], segments: &[Segment], hypothesis: &[(String, usize)], ties: Option<&mut [bool]>) -> Vec<Option<usize>> {
    // Time-constrained longest common subsequence. With equally many matches, prefer the smaller total distance
    // outside the phrase spans. Neither the AMI label nor the app's label can influence this alignment.
    let width = hypothesis.len() + 1;
    let mut scores = vec![(0usize, 0i64); (reference.len() + 1) * width];
    let diagonal = |i: usize, j: usize, scores: &[(usize, i64)]| {
        let expected = &reference[i - 1];
        let (word, segment) = &hypothesis[j - 1];
        let phrase = &segments[*segment];
        let distance = expected.distance(phrase);
        (expected.word == *word && distance <= MATCH_MARGIN_MS).then(|| {
            let (count, time) = scores[(i - 1) * width + j - 1];
            (count + 1, time - distance as i64)
        })
    };
    for i in 1..=reference.len() {
        for j in 1..=hypothesis.len() {
            let best = scores[(i - 1) * width + j].max(scores[i * width + j - 1]);
            scores[i * width + j] = diagonal(i, j, &scores).map_or(best, |score| best.max(score));
        }
    }
    // Follow every optimal path before choosing a single alignment. A tie between people for the same
    // occurrence or between phrases for the same reference word is no evidence for or against a name.
    if let Some(ties) = ties {
        let mut reachable = vec![false; scores.len()];
        let mut phrases = vec![None; reference.len()];
        reachable[scores.len() - 1] = true;
        for j in (1..width).rev() {
            let mut choices = Vec::new();
            for i in (1..=reference.len()).rev() {
                let cell = i * width + j;
                if !reachable[cell] {
                    continue;
                }
                reachable[cell - width] |= scores[cell - width] == scores[cell];
                reachable[cell - 1] |= scores[cell - 1] == scores[cell];
                if diagonal(i, j, &scores) == Some(scores[cell]) {
                    reachable[cell - width - 1] = true;
                    choices.push(i - 1);
                    let phrase = hypothesis[j - 1].1;
                    ties[i - 1] |= *phrases[i - 1].get_or_insert(phrase) != phrase;
                }
            }
            if choices.windows(2).any(|pair| reference[pair[0]].speaker != reference[pair[1]].speaker) {
                for index in choices {
                    ties[index] = true;
                }
            }
        }
    }
    let mut matched = vec![None; reference.len()];
    let (mut i, mut j) = (reference.len(), hypothesis.len());
    while i > 0 && j > 0 {
        let score = scores[i * width + j];
        if diagonal(i, j, &scores) == Some(score) {
            matched[i - 1] = Some(hypothesis[j - 1].1);
            i -= 1;
            j -= 1;
        } else if scores[(i - 1) * width + j] == score {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    matched
}

pub fn optimum<'a, const N: usize>(mapping: &BTreeMap<&'a str, [usize; N]>) -> (usize, [Option<&'a str>; N]) {
    // Exact one-to-one assignment. Each bit says a reference speaker already has one app label.
    // Reverse traversal ensures the same app label can be used only once. The sorted keys make ties reproducible.
    let mut best = vec![None; 1 << N];
    best[0] = Some((0usize, [None; N]));
    for (&label, weights) in mapping {
        for mask in (0..best.len()).rev() {
            let Some((score, assigned)) = best[mask] else {
                continue;
            };
            for (id, &weight) in weights.iter().enumerate() {
                let bit = 1 << id;
                if weight > 0 && mask & bit == 0 {
                    let next = &mut best[mask | bit];
                    let mut assigned = assigned;
                    assigned[id] = Some(label);
                    *next = (*next).max(Some((score + weight, assigned)));
                }
            }
        }
    }
    best.into_iter().flatten().max().unwrap()
}

#[test]
fn attribution_mapping_maximizes_correct_word_labels() {
    let counts = BTreeMap::from([("v1", [10, 9, 0, 0]), ("v2", [8, 0, 0, 0]), ("v3", [0, 0, 3, 2])]);
    assert_eq!(optimum(&counts), (20, [Some("v2"), Some("v1"), Some("v3"), None]));
}

#[test]
fn overlap_counts_people_and_preserves_a_short_reply_in_the_mix() {
    let data = br#"[{"speaker":"A","words":[["hello",1.1,1.7],["there",1.7,2.0]]},
                    {"speaker":"B","words":[["yes",3.4,3.6]]},{"speaker":"C","words":[["okay",5.0,5.8]]}]"#;
    let solo = ami(data, 1, 6);
    assert!(solo.iter().all(|word| word.simultaneous == 1 && !word.ambiguous));
    let mixed = ami_mix(data, &[(1, 2, 0), (3, 4, 0), (5, 6, 0)]);
    let reply = mixed.iter().find(|word| word.word == "yes").unwrap();
    assert_eq!((reply.from_ms, reply.short, reply.simultaneous), (500, true, 3));
    assert_eq!(mixed.last().unwrap().simultaneous, 1);
}
