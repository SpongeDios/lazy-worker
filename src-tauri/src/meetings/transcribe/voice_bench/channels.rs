//! Score routing, not waveform separation. During overlap the schedule tells us which channels
//! should be open, but cannot tell us which sounds actually survived on either output.
mod signal;
pub(super) use signal::Signal;

use super::score::MAX_PEOPLE;
use crate::{meetings::transcribe::attribution::optimum, platform::Turn};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn ratio(n: usize, d: usize) -> Option<f64> {
    (d != 0).then(|| n as f64 / d as f64)
}

#[derive(Default)]
struct Counts {
    wall: usize,
    reference: usize,
    routed: usize,
    correct: usize,
    confusion: usize,
    unattributed: usize,
}

impl Counts {
    fn report(&self) -> Value {
        // Every person-ms is correct, confused or missed. Every channel-ms is correct, confused
        // or extra. Unmapped channel time is a diagnostic subset of the latter two errors.
        let paired = self.correct + self.confusion;
        json!({
            "wall_ms": self.wall, "reference_ms": self.reference, "routed_ms": self.routed, "correct_ms": self.correct,
            "confusion_ms": self.confusion, "missed_ms": self.reference - paired, "extra_ms": self.routed - paired,
            "unattributed_ms": self.unattributed, "lost_ms": self.reference - self.correct,
            "precision": ratio(self.correct, self.routed), "recall": ratio(self.correct, self.reference),
        })
    }
}

#[derive(Default)]
struct History {
    ms: usize,
    correct: usize,
    overlap: usize,
    silence: usize,
    solo: BTreeMap<u32, usize>,
    previous: Option<u32>,
    switches: usize,
}

impl History {
    // Look through gaps, never infer a switch from an unordered set of simultaneous speakers.
    fn observe(&mut self, id: u32, ms: usize, unique: bool) {
        *self.solo.entry(id).or_default() += ms;
        if unique && self.previous.replace(id).is_some_and(|old| old != id) {
            self.switches += 1;
        }
    }
}

/// Intersect 20 ms truth frames with exact half-open turn boundaries, including sub-frame
/// changes of owner. Duplicate intervals for one label describe one channel, never two.
pub(super) fn score(active: &[u32], turns: &[Turn]) -> Value {
    assert!(active.iter().all(|mask| mask >> MAX_PEOPLE == 0));
    let end = active.len() as u64 * 20;
    let mut timeline: BTreeMap<_, BTreeSet<u32>> = (0..=end).step_by(20).map(|t| (t, BTreeSet::new())).collect();
    for turn in turns {
        timeline.entry(turn.start_ms.min(end)).or_default();
        timeline.entry(turn.end_ms.min(end)).or_default();
    }
    for turn in turns.iter().filter(|t| t.start_ms < t.end_ms) {
        for (_, ids) in timeline.range_mut(turn.start_ms..turn.end_ms) {
            ids.insert(turn.speaker);
        }
    }
    let spans = || timeline.iter().zip(timeline.keys().skip(1)).map(|((&start, ids), &stop)| {
        (active[start as usize / 20], ids, (stop - start) as usize)
    });
    let speakers = |mask: u32| (0..MAX_PEOPLE).filter(move |&i| mask & (1 << i) != 0);
    let mut weights = BTreeMap::new();
    for (mask, ids, ms) in spans() {
        for id in ids {
            let row = weights.entry(id.to_string()).or_insert([0; MAX_PEOPLE]);
            for person in speakers(mask) {
                row[person] += ms;
            }
        }
    }
    // Use the same global permutation for every slice, even for speakers seen only in overlap.
    let matrix = weights.iter().map(|(id, row)| (id.as_str(), *row)).collect();
    let (best, mapping) = optimum(&matrix);
    let tied = mapping.iter().enumerate().any(|(person, id)| {
        let Some(id) = id else { return false };
        let mut alternate = matrix.clone();
        alternate.get_mut(id).unwrap()[person] = 0;
        optimum(&alternate).0 == best
    });
    let mapped = mapping.map(|id| id.map(|s| s.parse::<u32>().unwrap()));
    let mut channels = BTreeMap::<u32, History>::new();
    let mut people = BTreeMap::<usize, History>::new();
    let mut total = Counts::default();
    let mut slices = [Counts::default(), Counts::default(), Counts::default()];
    for (mask, ids, ms) in spans() {
        let n = mask.count_ones() as usize;
        let mut correct = 0;
        for person in speakers(mask) {
            let p = people.entry(person).or_default();
            p.ms += ms;
            if let Some(id) = mapped[person].filter(|id| ids.contains(id)) {
                p.correct += ms;
                channels.entry(id).or_default().correct += ms;
                correct += 1;
            }
        }
        let mut unassigned = 0;
        for &id in ids {
            let c = channels.entry(id).or_default();
            c.ms += ms;
            unassigned += usize::from(!mapped.contains(&Some(id)));
            match n {
                0 => c.silence += ms,
                1 => {
                    let person = mask.trailing_zeros();
                    c.observe(person, ms, true);
                    people.get_mut(&(person as usize)).unwrap().observe(id, ms, ids.len() == 1);
                }
                _ => c.overlap += ms,
            }
        }
        for counts in [&mut total, &mut slices[n.min(2)]] {
            counts.wall += ms;
            counts.reference += ms * n;
            counts.routed += ms * ids.len();
            counts.correct += ms * correct;
            counts.confusion += ms * (n.min(ids.len()) - correct);
            counts.unattributed += ms * unassigned;
        }
    }
    assert_eq!(total.correct, best);
    let merges = channels.values().filter(|c| c.solo.len() > 1).count();
    let splits = people.values().filter(|p| p.solo.len() > 1).count();
    let channels: Vec<_> = channels.into_iter().map(|(id, c)| json!({
        "id": id, "person": mapped.iter().position(|&v| v == Some(id)), "routed_ms": c.ms,
        "correct_ms": c.correct, "precision": ratio(c.correct, c.ms), "other_ms": c.ms - c.correct - c.silence,
        "silence_ms": c.silence, "overlap_ms": c.overlap, "solo_by_person_ms": c.solo, "speaker_switches": c.switches,
    })).collect();
    let people: Vec<_> = people.into_iter().map(|(id, p)| json!({
        "id": id, "channel": mapped[id], "reference_ms": p.ms, "correct_ms": p.correct,
        "lost_ms": p.ms - p.correct, "recall": ratio(p.correct, p.ms), "channel_switches": p.switches,
    })).collect();
    json!({
        "total": total.report(), "silence": slices[0].report(), "solo": slices[1].report(), "overlap": slices[2].report(),
        "other_ms": total.routed - total.correct - slices[0].routed,
        "mapping_tied": tied, "merges": merges, "splits": splits, "channels": channels, "people": people,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(speaker: u32, start_ms: u64, end_ms: u64) -> Turn {
        Turn { speaker, start_ms, end_ms }
    }

    #[test]
    fn duplicate_intervals_do_not_cover_a_missing_interruption() {
        let result = score(&[1, 3, 2, 0], &[turn(91, 0, 40), turn(91, 5, 39), turn(7, 30, 65)]);
        assert_eq!(result["overlap"]["reference_ms"], 40);
        assert_eq!(result["overlap"]["correct_ms"], 30);
        assert_eq!(result["overlap"]["missed_ms"], 10);
        assert_eq!(result["total"]["extra_ms"], 5);
        assert_eq!(result["total"]["recall"], 70. / 80.);
        assert_eq!(result["channels"][0]["precision"], 30. / 35.);
        assert_eq!(result["people"][1]["channel"], 7);
        assert_eq!(result["mapping_tied"], false);
    }

    #[test]
    fn a_split_and_a_merge_cannot_cancel_each_other_out() {
        let result = score(&[1, 1, 2, 2, 2], &[turn(3, 0, 30), turn(8, 30, 100)]);
        assert_eq!(result["merges"], 1);
        assert_eq!(result["splits"], 1);
        assert_eq!(result["total"]["correct_ms"], 90);
        assert_eq!(result["total"]["confusion_ms"], 10);
        assert_eq!(result["total"]["missed_ms"], 0);
        assert_eq!(result["people"][0]["channel_switches"], 1);
        assert_eq!(result["channels"][1]["speaker_switches"], 1);
        assert_eq!(result["channels"][1]["other_ms"], 10);
    }

    #[test]
    fn simultaneous_routes_cannot_prove_the_identity_of_the_signal() {
        let result = score(&[31], &[turn(9, 0, 20), turn(11, 0, 20)]);
        assert_eq!(result["mapping_tied"], true);
        assert_eq!(result["total"]["correct_ms"], 40);
        assert_eq!(result["total"]["lost_ms"], 60);
        assert_eq!(result["merges"], 0);
        assert_eq!(result["splits"], 0);
    }

    #[test]
    fn surplus_and_abstaining_channels_cannot_earn_credit() {
        let result = score(&[1, 1], &[turn(1, 0, 40), turn(42, 0, 20)]);
        assert_eq!(result["total"]["unattributed_ms"], 20);
        assert_eq!(result["total"]["extra_ms"], 20);
        assert_eq!(result["total"]["correct_ms"], 40);
        assert!(result["channels"][1]["person"].is_null());
        assert_eq!(result["channels"][1]["precision"], 0.);
        let empty = score(&[1, 7], &[]);
        assert_eq!(empty["total"]["missed_ms"], 80);
        assert_eq!(empty["total"]["recall"], 0.);
        assert!(empty["total"]["precision"].is_null());
    }

    // Two correlated signals (one shared component) and known channel assignments from solo turns.
    fn crossing() -> (Vec<f32>, Vec<f32>, Value) {
        let a = [0.25, -0.25, 0.25, -0.25].repeat(240);
        let b = [0.25, 0., 0., -0.25].repeat(240);
        let routing = score(&[1, 3, 2], &[turn(9, 0, 40), turn(4, 20, 60)]);
        (a, b, routing)
    }

    #[test]
    fn projection_separates_correlated_sources_at_different_gains_and_ignores_duplicate_padding() {
        let (a, b, routing) = crossing();
        let mut signal = Signal::new(&[1, 3, 2], vec![a.clone(), b.clone()]);
        let mix: Vec<_> = a.iter().zip(&b).map(|(x, y)| -2. * (x + y)).collect();
        signal.observe(9, 0, &mix);
        signal.observe(9, 20, &mix[320..]);
        signal.observe(4, 0, &b);
        let result = signal.report(&routing);
        let bleed = |channel: usize| result["channels"][channel]["bleed_share"].as_f64().unwrap();
        assert!(bleed(0) < 1e-10);
        assert!((bleed(1) - 1. / 3.).abs() < 1e-10);
        assert_eq!(result["reference_ms"], 40);
        assert_eq!(result["target_dominant_ms"], 40);
        assert_eq!(result["swap_ms"], 0);
    }

    #[test]
    fn a_swap_in_half_a_frame_survives_even_with_perfect_routing() {
        let (a, b, routing) = crossing();
        let mut signal = Signal::new(&[1, 3, 2], vec![a.clone(), b.clone()]);
        signal.observe(9, 20, &b[320..480]);
        signal.observe(4, 20, &a[320..480]);
        signal.observe(4, 30, &a[480..640]); // one-sided, the other channel is missing
        let result = signal.report(&routing);
        assert_eq!(routing["total"]["recall"], 1.);
        assert_eq!(result["swap_ms"], 10);
        assert_eq!(result["swaps"][0]["first_ms"], 20);
        assert_eq!(result["other_dominant_ms"], 30);
        assert_eq!(result["target_dominant_ms"], 0);
        assert!(result["total"]["bleed_share"].as_f64().unwrap() > 0.99999);
    }

    #[test]
    fn the_quieter_half_of_an_audible_frame_still_counts() {
        let (mut a, b, routing) = crossing();
        for x in &mut a[320..480] { *x /= 100.; }
        let mut signal = Signal::new(&[1, 3, 2], vec![a.clone(), b.clone()]);
        signal.observe(9, 0, &a);
        signal.observe(4, 0, &b);
        assert_eq!(signal.report(&routing)["target_dominant_ms"], 40);
    }

    #[test]
    fn silence_collinear_sources_and_unmapped_channels_are_not_clean_speech() {
        let (a, b, routing) = crossing();
        let mut signal = Signal::new(&[1, 3, 2], vec![a.clone(), a.clone()]);
        signal.observe(9, 0, &[0.; 960]);
        let silent = signal.report(&routing);
        assert!(silent["total"]["target_share"].is_null());
        assert_eq!(silent["reference_ms"], 40);
        signal.observe(9, 0, &a);
        let unresolved = signal.report(&routing);
        assert_eq!(unresolved["total"]["residual_share"], 1.);
        assert_eq!(unresolved["total"]["ambiguous_ms"], 20);
        let mut unknown = Signal::new(&[1, 3, 2], vec![a.clone(), b]);
        unknown.observe(123, 0, &a);
        assert!(unknown.report(&routing)["total"]["unassigned_share"].as_f64().unwrap() > 0.99999);
    }
}
