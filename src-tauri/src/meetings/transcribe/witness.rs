//! A name may describe an independently verified channel. A mixed or
//! incomplete channel stays anonymous. Naming never changes the routing.

use super::{repass, unit, voices::SAME_VOICE, Segment, YOU};
use crate::meetings::{naming::{known, vote, Witnesses}, vault::Voices};
use std::collections::{BTreeMap, BTreeSet};

type Span = (u64, u64);

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) labels: BTreeMap<u32, String>,
    pub(super) window: Witnesses,
    pub(super) turns: Vec<vote::Turn>,
    /// A correction or a crossing can be useful for anonymous routing but
    /// cannot authenticate an entire channel.
    pub(super) uncertain: BTreeSet<u32>,
    sounds: BTreeMap<Span, Vec<f32>>,
}

fn similarity(x: &[f32], y: &[f32]) -> f32 {
    x.iter().zip(y).map(|(x, y)| x * y).sum()
}

// The tile and audio must agree on three different solo utterances. Short
// utterances can score below the cross-meeting threshold, but only as a
// consistent group, corroborated by another phrase at the full threshold.
const WITNESS_MIN: f32 = 0.50;

fn sum_of(anchors: &[&[f32]]) -> Option<Vec<f32>> {
    if anchors.len() < vote::NEED as usize { return None }
    let mut sum = vec![0.; anchors[0].len()];
    for sound in anchors {
        if sound.len() != sum.len() { return None }
        for (s, x) in sum.iter_mut().zip(*sound) { *s += x }
    }
    Some(sum)
}

fn corroborate(anchors: &[&[f32]], others: &[&[f32]], rivals: &[&[f32]]) -> Option<()> {
    let sum = sum_of(anchors)?;
    let reference = unit(&sum)?;
    // A competing label can veto an attribution, never provide a name.
    let contested = |sound: &[f32], score: f32| rivals.iter().any(|other| {
        other.len() == sound.len() && similarity(sound, other) >= score.max(known::MIN_SCORE)
    });
    let (mut low, mut total) = (1_f32, 0.);
    for sound in anchors {
        let rest: Vec<_> = sum.iter().zip(*sound).map(|(s, x)| s - x).collect();
        let score = similarity(sound, &unit(&rest)?);
        if contested(sound, score) { return None }
        low = low.min(score);
        total += score;
    }
    // Never let unobserved fragments reinforce one another. The reference
    // stays fixed even when many other phrases pass the threshold.
    for sound in others {
        let score = similarity(&reference, sound);
        if sound.len() != sum.len() || !score.is_finite() || score < known::MIN_SCORE || contested(sound, score) { return None }
    }
    if low < known::MIN_SCORE && (low < WITNESS_MIN || total / anchors.len() as f32 - low > known::MIN_MARGIN || others.is_empty()) {
        return None;
    }
    Some(())
}

impl Evidence {
    /// Original, unmixed intervals only. Captured before sending any words
    /// to the decoder. A repeated or split line cannot multiply its weight.
    pub(super) fn record(&mut self, voice: &str, start_ms: u64, end_ms: u64, sound: Vec<f32>) {
        if self.sounds.contains_key(&(start_ms, end_ms)) { return }
        self.sounds.insert((start_ms, end_ms), sound);
        self.turns.push(vote::Turn { id: self.turns.len() as u64, voice: voice.to_owned(), start_ms, end_ms });
    }

    fn sound(&self, turn: &vote::Turn) -> Option<&[f32]> {
        self.sounds.get(&(turn.start_ms, turn.end_ms)).map(Vec::as_slice)
    }

    /// A stored print must never include a separator output or be weighted by
    /// decoder timings. An inconsistent group cannot enroll a known speaker.
    fn independent(&self, id: &str) -> bool {
        let mut ids = self.labels.iter().filter(|(_, voice)| *voice == id);
        ids.next().is_some_and(|(key, _)| id != YOU && ids.next().is_none() && !self.uncertain.contains(key))
    }

    pub(super) fn untouched(&self, id: &str, live: &[repass::Live], voices: &Voices) -> bool {
        if voices.resolve(id) != id || voices.merged.values().any(|to| to == id) { return false }
        !live.iter().any(|l| (l.settled || l.channel == 0) && (l.speaker.as_deref() == Some(id)
            || (l.channel == 1 && self.turns.iter().any(|t| t.voice == id && t.start_ms < l.end_ms && l.start_ms < t.end_ms))))
    }

    pub(super) fn prints(&self) -> Vec<(String, Vec<f32>, u64)> {
        let mut totals = BTreeMap::new();
        let mut rejected = BTreeSet::new();
        let mut examples = BTreeMap::<&str, Vec<&[f32]>>::new();
        for turn in &self.turns {
            let id = turn.voice.as_str();
            if rejected.contains(id) { continue }
            let Some(sound) = self.sound(turn) else { continue };
            let group = examples.entry(id).or_default();
            if (group.is_empty() && !self.independent(id))
                || group.iter().any(|other| other.len() != sound.len() || similarity(other, sound) < SAME_VOICE) {
                rejected.insert(id);
                totals.remove(id);
                continue;
            }
            group.push(sound);
            let ms = turn.end_ms - turn.start_ms;
            let (sum, duration) = totals.entry(turn.voice.clone()).or_insert_with(|| (vec![0.; sound.len()], 0));
            for (total, sample) in sum.iter_mut().zip(sound) { *total += sample * ms as f32 }
            *duration += ms;
        }
        totals.into_iter().filter_map(|(id, (sum, ms))| Some((id, unit(&sum)?, ms))).collect()
    }

    // Run inside the replacement plan, so even a last-second manual edit wins.
    pub(super) fn review(&self, lines: &[Segment], live: &[repass::Live], voices: &Voices) -> BTreeMap<String, vote::Tally> {
        let reserved = |id: &str| id == YOU || voices.names.contains_key(id) || voices.rejected.contains_key(id)
            || voices.known.contains_key(id) || voices.assigned.contains_key(id) || voices.merged.contains_key(id)
            || voices.merged.values().any(|v| v == id) || voices.proposals.contains_key(id)
            || live.iter().any(|l| l.speaker.as_deref() == Some(id) && (l.settled || l.channel == 0));
        let mut reviewed = BTreeMap::new();
        if self.window.candidates.is_empty() { return reviewed }
        let mut groups: BTreeMap<&str, Vec<&[f32]>> = BTreeMap::new();
        for turn in &self.turns {
            if let Some(sound) = self.sound(turn) { groups.entry(&turn.voice).or_default().push(sound) }
        }
        let references: Vec<_> = groups.into_iter().filter_map(|(id, sounds)| Some((id, unit(&sum_of(&sounds)?)?))).collect();
        'candidate: for (id, (name, witnessed)) in &self.window.candidates {
            if reserved(id) || !self.independent(id) || !self.untouched(id, live, voices)
                || voices.names.values().any(|n| vote::same(n, name))
                || voices.proposals.values().any(|p| vote::same(&p.name, name)) { continue }
            let key = vote::key(name);
            let Some(mut votes) = vote::tally(&self.window.sightings, witnessed).remove(id) else { continue };
            if votes.names.len() != 1 || votes.lines.get(&key).is_none_or(|ids| ids.len() != witnessed.len())
                || vote::propose(&votes, &BTreeSet::new()).is_none() { continue }
            let anchors: Vec<_> = witnessed.iter().filter_map(|w| self.sound(w)).collect();
            if anchors.len() != witnessed.len() { continue }
            let rivals: Vec<_> = references.iter().filter(|(other, _)| *other != id).map(|(_, sound)| sound.as_slice()).collect();
            let channel: Vec<_> = self.turns.iter().filter(|t| t.voice == *id).collect();
            let Some(others) = channel.iter().filter(|t| !votes.lines[&key].contains(&t.id))
                .map(|t| self.sound(t)).collect::<Option<Vec<_>>>() else { continue };
            if corroborate(&anchors, &others, &rivals).is_none() { continue }

            // Project votes onto the saved text without counting a decoder split
            // twice. Any unverified line or competing voice vetoes the whole name.
            let mut direct = BTreeSet::new();
            for line in lines {
                if line.speaker.as_deref() == Some(YOU) { continue }
                let mut covered = false;
                for turn in channel.iter().filter(|t| t.start_ms < line.end_ms && line.start_ms < t.end_ms) {
                    if line.speaker.as_ref() != Some(id) { continue 'candidate }
                    covered = true;
                    if votes.lines[&key].contains(&turn.id) { direct.insert(line.id); }
                }
                if !covered && line.speaker.as_ref() == Some(id) { continue 'candidate }
            }
            if direct.is_empty() { continue }
            votes.lines.insert(key, direct);
            reviewed.insert(id.clone(), votes);
        }
        reviewed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{tests::{meeting, Folder}, Event};
    use crate::{meetings::{naming::Naming, vault::{Transcript, Vault, Voiceprint}}, platform::fake};
    use std::sync::Arc;

    const A: &[f32] = &[1., 0.];
    const B: &[f32] = &[0.55, 0.83516467];

    #[test]
    fn guesses_cannot_vote_for_each_other_or_rescue_an_outlier() {
        for count in [1, 2, 20] {
            assert!(corroborate(&[A, A, A], &vec![B; count], &[]).is_none());
        }
        assert!(corroborate(&[A, A, B], &[A], &[]).is_none());
        assert!(corroborate(&[A, A], &[A], &[]).is_none());
        assert!(corroborate(&[A, A, A], &[B, A], &[]).is_none());
        assert!(corroborate(&[A, A, A], &[A], &[]).is_some());
        let near: &[f32] = &[0.8, 0.6];
        assert!(corroborate(&[A, A, A], &[near], &[near]).is_none());
        assert!(corroborate(&[A, A, near], &[], &[near]).is_none());
    }

    fn line(id: u64, start_ms: u64, voice: &str) -> Segment {
        Segment { id, start_ms, end_ms: start_ms + 1800, speaker: Some(voice.into()), text: format!("line {id}"), tentative: false, model: None }
    }

    fn evidence(lines: &[Segment]) -> Evidence {
        let sightings = [800, 4800, 8800].map(|at_ms| vote::Sighting { at_ms, name: "Dana".into() }).to_vec();
        let mut evidence = Evidence::default();
        evidence.labels.insert(5, "v1".into());
        for line in lines {
            evidence.record(line.speaker.as_deref().unwrap(), line.start_ms, line.end_ms, if line.id <= 3 { A } else { B }.to_vec());
        }
        let turns = evidence.turns[..3].to_vec();
        evidence.window = Witnesses { candidates: BTreeMap::from([("v1".into(), ("Dana".into(), turns))]), sightings };
        evidence
    }

    #[test]
    fn decoder_splits_cannot_change_the_channel_or_multiply_its_witnesses() {
        let mut lines = vec![line(1, 0, "v1"), line(2, 4000, "v1"), line(3, 8000, "v1")];
        let mut proof = evidence(&lines);
        proof.record("v1", 0, 1800, A.to_vec());
        lines[0].end_ms = 850;
        lines.insert(1, Segment { start_ms: 855, ..line(4, 0, "v1") });
        let votes = proof.review(&lines, &[], &Voices::default());
        assert_eq!(votes["v1"].total, 3);
        assert_eq!(votes["v1"].lines["dana"].len(), 4);
        assert_eq!(proof.prints(), [("v1".into(), A.to_vec(), 5400)]);

        // Missing evidence for a fourth utterance is not evidence of a different person.
        lines.push(line(5, 12000, "v1"));
        assert!(proof.review(&lines, &[], &Voices::default()).is_empty());
        assert!(lines.iter().all(|l| l.speaker.as_deref() == Some("v1")));
        proof.uncertain.insert(5);
        assert!(proof.prints().is_empty());
    }

    #[test]
    fn a_long_solo_can_supply_three_disjoint_measurements_even_with_one_text_line() {
        let mut proof = evidence(&[line(1, 0, "v1"), line(2, 4000, "v1"), line(3, 8000, "v1")]);
        for i in 0..3 {
            let span = &mut proof.turns[i];
            proof.sounds.remove(&(span.start_ms, span.end_ms));
            span.end_ms = span.start_ms + 4000;
            proof.sounds.insert((span.start_ms, span.end_ms), A.to_vec());
        }
        proof.window.candidates.get_mut("v1").unwrap().1 = proof.turns.clone();
        let lines = [Segment { end_ms: 12_000, ..line(13, 0, "v1") }];
        let votes = proof.review(&lines, &[], &Voices::default());
        assert_eq!(votes["v1"].total, 3);
        assert_eq!(votes["v1"].lines["dana"], BTreeSet::from([13]));
        assert_eq!(proof.prints(), [("v1".into(), A.to_vec(), 12_000)]);
    }

    #[test]
    fn each_sound_in_a_saved_voice_must_agree_with_every_other_sound() {
        let mut proof = Evidence::default();
        proof.labels.insert(4, "v1".into());
        for i in 0..4 {
            proof.record("v1", i * 2000, i * 2000 + 1500, vec![1., 0., 0.]);
        }
        assert_eq!(proof.prints(), [("v1".into(), vec![1., 0., 0.], 6000)]);
        proof.labels.insert(8, "v1".into());
        assert!(proof.prints().is_empty());
        proof.labels.remove(&8);
        // Both match the first two, but disagree with one another.
        proof.sounds.insert((4000, 5500), vec![0.8, 0.6, 0.]);
        proof.sounds.insert((6000, 7500), vec![0.8, -0.6, 0.]);
        assert!(proof.prints().is_empty());
    }

    #[test]
    fn a_split_cannot_lend_a_name_to_the_adjacent_voice() {
        let mut lines = vec![line(1, 0, "v1"), line(2, 4000, "v1"), line(3, 8000, "v1")];
        let mut proof = evidence(&lines);
        lines[0].start_ms = 900;
        lines.insert(0, Segment { end_ms: 890, ..line(4, 0, "v2") });
        proof.sounds.insert((900, 1800), B.to_vec());
        let voices = Voices::default();
        assert!(proof.review(&lines, &[], &voices).is_empty());
        proof.sounds.insert((900, 1800), A.to_vec());
        proof.sounds.remove(&(0, 1800));
        assert!(proof.review(&lines, &[], &voices).is_empty());
        proof.sounds.insert((0, 1800), A.to_vec());
        proof.window.sightings[0].at_ms = 299;
        assert!(proof.review(&lines, &[], &voices).is_empty());
        proof.window.sightings[0].at_ms = 800;
        assert!(proof.review(&lines, &[], &voices).is_empty());
        assert_eq!(lines[0].speaker.as_deref(), Some("v2"));
        assert_eq!(lines[1].speaker.as_deref(), Some("v1"));
    }

    #[test]
    fn last_second_corrections_rejections_and_name_conflicts_win() {
        let lines = vec![line(1, 0, "v1"), line(2, 4000, "v1"), line(3, 8000, "v1")];
        let proof = evidence(&lines);
        let edit = repass::Live { id: 1, start_ms: 0, end_ms: 1800, channel: 1, speaker: Some("v1".into()), settled: true, words: 1 };
        let mut voices = Voices::default();
        assert!(proof.review(&lines, &[edit], &voices).is_empty());
        voices.names.insert("v2".into(), "Dána".into());
        assert!(proof.review(&lines, &[], &voices).is_empty());
        voices.names.clear();
        voices.rejected.insert("v1".into(), vec!["dana".into()]);
        assert!(proof.review(&lines, &[], &voices).is_empty());
        assert!(lines.iter().all(|l| l.speaker.as_deref() == Some("v1")));
    }

    #[test]
    fn confirming_a_reviewed_name_after_reopening_never_learns_the_mixed_print() {
        let folder = Folder(crate::test_support::fresh_path("lw-witness"));
        let system = fake::system();
        let vault = Arc::new(Vault::new(folder.0.join("meetings"), system.secrets, system.verification, system.session_activity));
        vault.unlock(false).unwrap();
        let id = meeting(&vault);
        let naming = Naming::new(vault.clone());
        let lines = vec![line(1, 0, "v1"), line(2, 4000, "v1"), line(3, 8000, "v1"), line(4, 12000, "v1"), line(5, 16000, "v2")];
        for l in &lines { vault.append_segment(&id, l).unwrap() }
        vault.put_voiceprint(Some(&id), &Voiceprint { id: "v1".into(), embedding: B.to_vec(), speech_ms: 12000, ..Default::default() }).unwrap();
        naming.acoustics(&id, BTreeSet::from(["v1".into()]), &[], None);
        naming.heard(&Event::Segments { meeting: id.clone(), segments: lines.clone() });
        for at in [800, 4800, 8800] { naming.sighted(&id, at, "Dana", "teams") }
        assert!(vault.voices(&id).unwrap().proposals.is_empty());
        let mut proof = evidence(&lines);
        proof.window = naming.witnesses(&id, &proof.turns);
        assert!(proof.review(&lines, &[], &Voices::default()).is_empty());
        // A later acoustic pass independently finds a clean channel. Its
        // name must not inherit the old mixed channel's stored voiceprint.
        let mut segments = lines.clone();
        for segment in &mut segments[..3] { segment.speaker = Some("v3".into()); }
        let mut proof = evidence(&segments);
        proof.labels.insert(5, "v3".into());
        proof.window = naming.witnesses(&id, &proof.turns);
        let mut reviewed = BTreeMap::new();
        let saved = vault.replace_transcript(&id, 0, |_, voices| {
            reviewed = proof.review(&segments, &[], voices);
            Some(Transcript { segments, moved: BTreeMap::new() })
        }).unwrap().unwrap();
        naming.reviewed(&id, reviewed, &[]);
        naming.heard(&Event::Replaced { meeting: id.clone(), segments: saved });
        naming.finish(&id);
        vault.lock();
        vault.unlock(false).unwrap();
        assert_eq!(vault.voices(&id).unwrap().proposals["v3"].name, "Dana");
        naming.name(&id, "v3", "Dana").unwrap();
        vault.lock();
        vault.unlock(false).unwrap();
        let voices = vault.voices(&id).unwrap();
        assert_eq!(voices.names, BTreeMap::from([("v3".into(), "Dana".into())]));
        let read = vault.read(&id).unwrap();
        assert_eq!(read.segments.len(), 5);
        for s in read.segments {
            assert_eq!(s.speaker.as_deref(), match s.id { 1..=3 => Some("v3"), 4 => Some("v1"), _ => Some("v2") });
        }
        assert!(vault.voiceprints(None).unwrap().is_empty());
    }
}
