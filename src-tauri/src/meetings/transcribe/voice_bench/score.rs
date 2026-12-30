//! Score word recognition, anonymous labels and names separately. An absent reply is still part of the denominator.
use super::{words, Reference, Segment, Voices, YOU};
use crate::meetings::transcribe::attribution::{optimum, ordered};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

// The exact assignment costs 2^N for N reference speakers, regardless of how many labels the app invents.
pub const MAX_PEOPLE: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub total: usize,
    pub matched: usize,
    pub ambiguous: usize,
    pub unlabeled: usize,
    pub correct: usize,
    pub named: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Score {
    pub labels: usize,
    pub people: BTreeMap<usize, Counts>,
    pub short: Counts,
    pub short_by_person: BTreeMap<usize, Counts>,
    pub overlap: Counts,
    pub overlap_by_person: BTreeMap<usize, Counts>,
    pub simultaneous: BTreeMap<usize, Counts>,
    pub wrong_name: usize,
    pub wrong_channel: usize,
}

impl Score {
    pub fn named_people(&self) -> usize {
        self.people.values().filter(|c| c.named > 0).count()
    }

    pub fn problems(&self) -> Vec<&'static str> {
        let mut issues = Vec::new();
        if self.labels != self.people.len() {
            issues.push(if self.labels < self.people.len() { "too-few-voices" } else { "extra-voices" });
        }
        if self.people.values().any(|p| p.matched == 0 && p.ambiguous < p.total) {
            issues.push("person-not-transcribed");
        }
        if self.people.values().any(|p| p.matched > 0 && p.correct * 2 <= p.matched) {
            issues.push("person-misattributed");
        }
        if self.people.values().any(|p| p.total > p.ambiguous && p.correct * 2 <= p.total - p.ambiguous) {
            issues.push("person-lost-half-or-more");
        }
        if self.short.total > self.short.ambiguous && self.short.correct == 0 {
            issues.push("all-short-turns-lost");
        } else if self.short_by_person.values().any(|p| p.total > p.ambiguous && p.correct == 0) {
            issues.push("speaker-lost-in-short-turns");
        }
        if self.overlap_by_person.values().any(|p| p.total > p.ambiguous && p.correct == 0) {
            issues.push("speaker-lost-in-overlap");
        }
        if self.wrong_name > 0 {
            issues.push("wrong-name");
        }
        if self.wrong_channel > 0 {
            issues.push("wrong-channel");
        }
        issues
    }

    pub fn summary(&self) -> String {
        let people: Vec<_> = self.people.iter().map(|(id, c)| format!("{id}={}/{}/{}", c.correct, c.matched, c.total)).collect();
        format!(
            "{} voices [{}] short {}/{} overlap {}/{} wrong-name {}",
            self.labels,
            people.join(" "),
            self.short.correct,
            self.short.total,
            self.overlap.correct,
            self.overlap.total,
            self.wrong_name
        )
    }
}

/// An interruption may be delivered in a separate phrase after the whole interrupted sentence. Align occurrences
/// of each token by time independently. A single recognized token can still cover at most one reference word.
fn matched_words(reference: &[Reference], lines: &[Segment]) -> (Vec<Option<usize>>, Vec<bool>) {
    let mut positions = BTreeMap::<&str, Vec<usize>>::new();
    for (i, word) in reference.iter().enumerate() {
        positions.entry(&word.word).or_default().push(i);
    }
    let mut occurrences = BTreeMap::<String, Vec<(String, usize)>>::new();
    for (i, line) in lines.iter().enumerate() {
        for word in words(&line.text) {
            occurrences.entry(word.clone()).or_default().push((word, i));
        }
    }
    let mut matches = vec![None; reference.len()];
    let mut ambiguous: Vec<_> = reference.iter().map(|word| word.ambiguous).collect();
    for (word, indices) in positions {
        let Some(tokens) = occurrences.get(word) else { continue };
        let expected: Vec<_> = indices.iter().map(|i| reference[*i].clone()).collect();
        let mut ties = vec![false; expected.len()];
        let aligned = ordered(&expected, lines, tokens, Some(&mut ties));
        for ((i, label), tied) in indices.into_iter().zip(aligned).zip(ties) {
            ambiguous[i] |= tied;
            if !ambiguous[i] {
                matches[i] = label;
            }
        }
    }
    (matches, ambiguous)
}

/// A proposal already labels each of that voice's lines in the view.
/// Neither its name nor the owner's channel may be permuted away by the anonymous matching.
pub fn transcript(reference: &[Reference], lines: &[Segment], voices: &Voices, identities: &BTreeMap<usize, String>, mic: bool) -> Score {
    assert!(!reference.is_empty(), "empty reference");
    let (matches, ambiguous) = matched_words(reference, lines);
    let labels: Vec<_> = lines.iter().map(|line| line.speaker.as_deref().map(|id| voices.resolve(id))).collect();
    let mut weights = BTreeMap::new();
    for (word, segment) in reference.iter().zip(&matches) {
        if let Some(label) = segment.and_then(|i| labels[i]) {
            weights.entry(label).or_insert([0; MAX_PEOPLE])[word.speaker] += 1;
        }
    }
    let (_, mapping) = optimum(&weights);
    let mut score = Score { labels: labels.iter().flatten().collect::<BTreeSet<_>>().len(), ..Score::default() };
    for ((word, segment), uncertain) in reference.iter().zip(matches).zip(ambiguous) {
        let label = segment.and_then(|index| labels[index]);
        let name = label.and_then(|id| voices.names.get(id).or_else(|| voices.proposals.get(id).map(|p| &p.name)));
        let named = name.is_some();
        if name.is_some_and(|name| identities.get(&word.speaker) != Some(name)) {
            score.wrong_name += 1;
        }
        if label.is_some_and(|id| (id == YOU) != (mic && word.speaker == 0)) {
            score.wrong_channel += 1;
        }
        let count = |c: &mut Counts| {
            c.total += 1;
            c.ambiguous += usize::from(uncertain);
            c.matched += usize::from(segment.is_some());
            c.unlabeled += usize::from(segment.is_some() && label.is_none());
            c.correct += usize::from(label.is_some() && label == mapping[word.speaker]);
            c.named += usize::from(named);
        };
        count(score.people.entry(word.speaker).or_default());
        if word.short {
            count(&mut score.short);
            count(score.short_by_person.entry(word.speaker).or_default());
        }
        if word.simultaneous > 0 {
            count(score.simultaneous.entry(word.simultaneous).or_default());
        }
        if word.simultaneous > 1 {
            count(&mut score.overlap);
            count(score.overlap_by_person.entry(word.speaker).or_default());
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meetings::transcribe::voice_bench::windows::HOST;

    fn host() -> BTreeMap<usize, String> {
        BTreeMap::from([(0, HOST.to_owned())])
    }

    fn line(text: &str, speaker: &str) -> Segment {
        Segment { id: 1, start_ms: 0, end_ms: 2000, text: text.into(), speaker: Some(speaker.into()), tentative: false, model: None }
    }

    fn word(text: &str, speaker: usize) -> Reference {
        Reference {
            word: text.into(),
            speaker,
            from_ms: 500,
            to_ms: 500,
            short: speaker != 0,
            ambiguous: false,
            simultaneous: if speaker == 2 { 2 } else { 1 },
        }
    }

    #[test]
    fn the_loudest_person_cannot_hide_a_missing_reply_or_a_reply_given_their_name() {
        let mut words = vec![word("blue", 0); 98];
        words.extend([word("red", 1), word("green", 2)]);
        let mut voices = Voices::default();
        voices.names.insert("v1".into(), HOST.into());
        let score = transcript(&words, &[line(&("blue ".repeat(98) + "red"), "v1")], &voices, &host(), false);
        assert_eq!(score.people[&0].correct, 98);
        assert_eq!(score.people[&1].correct, 0);
        assert_eq!(score.short, Counts { total: 2, matched: 1, named: 1, ..Counts::default() });
        assert_eq!(score.overlap.total, 1);
        assert_eq!(score.overlap.matched, 0);
        assert_eq!(score.wrong_name, 1);
        assert_eq!(score.named_people(), 2);
        assert!(score.problems().contains(&"person-not-transcribed"));
        assert!(score.problems().contains(&"person-misattributed"));
    }

    #[test]
    fn a_perfect_count_cannot_hide_swapped_names_or_a_merge() {
        let words = [word("red", 0), word("blue", 1), word("no", 2)];
        let lines = [line("Red!", "v8"), line("Blue.", "v1"), line("No.", "v3")];
        let mut voices = Voices::default();
        assert!(transcript(&words, &lines, &voices, &BTreeMap::new(), false).problems().is_empty());
        voices.names.insert("v1".into(), HOST.into());
        assert_eq!(transcript(&words, &lines, &voices, &host(), false).problems(), ["wrong-name"]);
        voices.merged.insert("v8".into(), "v1".into());
        assert_eq!(transcript(&words, &lines, &voices, &host(), false).labels, 2);
    }

    #[test]
    fn interleaved_words_may_arrive_as_whole_phrases_but_each_word_counts_only_once() {
        let mut words = [word("red", 0), word("blue", 1), word("green", 0), word("yellow", 1)];
        for w in &mut words {
            w.simultaneous = 2;
        }
        let lines = [line("blue yellow", "v1"), line("red green", "v2")];
        let score = transcript(&words, &lines, &Voices::default(), &BTreeMap::new(), false);
        assert_eq!(score.overlap.correct, 4);
        assert!(score.problems().is_empty());
        words[2].word = "red".into();
        assert_eq!(transcript(&words, &lines, &Voices::default(), &BTreeMap::new(), false).overlap.matched, 3);
    }

    #[test]
    fn a_reply_inside_another_phrase_survives_even_between_two_word_midpoints() {
        let mut words = [word("red", 0), word("blue", 1), word("green", 0)];
        for (i, word) in words.iter_mut().enumerate() {
            word.from_ms = 100 + i as u64 * 450;
            word.to_ms = word.from_ms;
        }
        let mut reply = line("blue", "v1");
        reply.start_ms = 400;
        reply.end_ms = 600;
        let lines = [line("red green", "v2"), reply];
        let score = transcript(&words, &lines, &Voices::default(), &BTreeMap::new(), false);
        assert_eq!(score.people[&0].correct, 2);
        assert_eq!(score.people[&1].correct, 1);
        assert!(score.problems().is_empty());
    }

    #[test]
    fn two_people_saying_the_same_word_at_once_do_not_prove_a_wrong_name() {
        let data = br#"[{"speaker":"A","words":[["yes",0.1,0.8]]},{"speaker":"B","words":[["yes",0.4,1.0]]}]"#;
        let words = crate::meetings::transcribe::attribution::ami(data, 0, 1);
        let mut voices = Voices::default();
        voices.names.insert("v1".into(), HOST.into());
        let score = transcript(&words, &[line("yes", "v1")], &voices, &host(), false);
        assert_eq!(score.overlap.ambiguous, 2);
        assert_eq!(score.wrong_name, 0);
        assert_eq!(score.problems(), ["too-few-voices"]);
    }

    #[test]
    fn one_broad_phrase_cannot_settle_which_of_two_people_replied() {
        let data = br#"[{"speaker":"A","words":[["yes",0.1,0.3]]},{"speaker":"B","words":[["yes",1.1,1.3]]}]"#;
        let reference = crate::meetings::transcribe::attribution::ami(data, 0, 2);
        assert!(reference.iter().all(|w| !w.ambiguous));
        let mut voices = Voices::default();
        voices.names.insert("v1".into(), HOST.into());
        let score = transcript(&reference, &[line("yes", "v1")], &voices, &host(), false);
        assert_eq!(score.wrong_name, 0);
        assert_eq!(score.short.ambiguous, 2);
        let mut late = line("yes", "v1");
        late.start_ms = 1050;
        let clear = transcript(&reference, &[late], &voices, &host(), false);
        assert_eq!(clear.wrong_name, 1);
        assert_eq!(clear.short.ambiguous, 0);
    }

    #[test]
    fn duplicate_recognition_in_two_simultaneous_lines_cannot_decide_whose_name_was_wrong() {
        let reference = [word("yes", 1)];
        let mut voices = Voices::default();
        voices.names.insert("v1".into(), HOST.into());
        for labels in [["v1", "v2"], ["v2", "v1"]] {
            let lines = labels.map(|id| line("yes", id));
            let score = transcript(&reference, &lines, &voices, &host(), false);
            assert_eq!(score.wrong_name, 0);
            assert_eq!(score.short.ambiguous, 1);
        }
    }

    #[test]
    fn one_word_cannot_match_twice_or_cover_a_later_interjection() {
        let mut late = word("yes", 2);
        late.from_ms = 3000;
        late.to_ms = 3000;
        // Two occurrences by the same person avoid an identity tie. Only one can get credit.
        let score = transcript(&[word("yes", 0), word("yes", 0), late], &[line("yes", "v1")], &Voices::default(), &BTreeMap::new(), false);
        assert_eq!(score.people.values().map(|c| c.matched).sum::<usize>(), 1);
        assert_eq!(score.people[&2].matched, 0);
    }
}
