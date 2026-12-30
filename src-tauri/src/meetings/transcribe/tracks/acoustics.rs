//! Recheck a change of speaker hidden inside a diarizer turn. All intervals
//! and all reference voices come from the original signal, before decoding.

use super::{chunker, Code, Evidence, Rereader, Turn, FRAME};
use crate::meetings::naming::{known, vote};
use std::collections::{BTreeMap, BTreeSet};

const PER_MS: usize = FRAME / 10;

fn clip(samples: &[f32], start: u64, end: u64) -> &[f32] {
    &samples[start as usize * PER_MS..end as usize * PER_MS]
}

// Subtract every crossing, even a brief interruption the separator cannot handle.
// A gap in a label can be one continuous word, but a real pause stays a boundary.
fn solo(samples: &[f32], turns: &[Turn]) -> Vec<Turn> {
    let crossings = vote::overlap(turns);
    let mut single = Vec::new();
    for &turn in turns {
        let mut at = turn.start_ms;
        let first = crossings.partition_point(|s| s.end <= at);
        for s in crossings[first..].iter().take_while(|s| s.start < turn.end_ms) {
            if at < s.start { single.push(Turn { start_ms: at, end_ms: s.start, ..turn }) }
            at = s.end;
        }
        if at < turn.end_ms { single.push(Turn { start_ms: at, ..turn }) }
    }
    single.sort_by_key(|t| t.start_ms);
    let mut out: Vec<Turn> = Vec::new();
    for turn in single {
        if let Some(last) = out.last_mut().filter(|t| t.speaker == turn.speaker && turn.start_ms <= t.end_ms + 200) {
            let i = crossings.partition_point(|s| s.end <= last.end_ms);
            if crossings.get(i).is_none_or(|s| s.start >= turn.start_ms)
                && (turn.start_ms == last.end_ms || chunker::continuous(clip(samples, last.end_ms, turn.start_ms))) {
                last.end_ms = turn.end_ms;
                continue;
            }
        }
        out.push(turn);
    }
    out
}

fn split(turn: Turn, pauses: &[u64]) -> Vec<Turn> {
    let first = pauses.partition_point(|&at| at < turn.start_ms + 300);
    let mut start_ms = turn.start_ms;
    let mut pieces = Vec::new();
    for &end_ms in pauses[first..].iter().take_while(|&&at| at + 300 <= turn.end_ms) {
        pieces.push(Turn { start_ms, end_ms, ..turn });
        start_ms = end_ms;
    }
    pieces.push(Turn { start_ms, ..turn });
    pieces
}

// Keep the entire parent turn out of its own comparison. Reassigning the
// first part must not reinforce a guess for the next. Require a competing
// reference for every voice instead of preferring the best represented one.
fn identify(probe: &[f32], parent: Turn, refs: &[(Turn, Vec<f32>)], people: usize) -> Option<u32> {
    let mut sums = BTreeMap::new();
    for (t, v) in refs {
        if *t == parent || v.len() != probe.len() { continue }
        let sum = sums.entry(t.speaker).or_insert_with(|| vec![0.; probe.len()]);
        for (a, b) in sum.iter_mut().zip(v) { *a += b }
    }
    if sums.len() != people || people < 2 { return None }
    let mut best = (None, f32::NEG_INFINITY);
    let mut second = f32::NEG_INFINITY;
    for (id, sum) in sums {
        let profile = known::normalized(&sum)?;
        let score: f32 = probe.iter().zip(&profile).map(|(a, b)| a * b).sum();
        if score > best.1 {
            second = best.1;
            best = (Some(id), score);
        } else {
            second = second.max(score);
        }
    }
    // Short replies may correct an anonymous channel only. The stricter
    // cross-meeting voiceprint threshold still applies to identity.
    best.0.filter(|_| best.1 >= 0.50 && best.1 - second >= known::MIN_MARGIN)
}

// For a short reply include its natural edges. Stop before any other
// activity. Do not pad a voice measurement with artificial silence.
fn context(part: Turn, turns: &[Turn], end: u64) -> (u64, u64) {
    let mut from = part.start_ms.saturating_sub(160);
    let mut to = end.min(part.end_ms + 160);
    for t in turns {
        if t.start_ms < part.start_ms { from = from.max(t.end_ms.min(part.start_ms)) }
        if t.end_ms > part.end_ms { to = to.min(t.start_ms.max(part.end_ms)) }
    }
    (from, to)
}

// A channel change here is a routing decision, never a new voice enrollment.
// Only original, uninterrupted solo intervals support a name or a voiceprint.
pub(super) fn measure(reader: &mut Rereader<'_>, samples: &[f32], origin: u64, turns: &[Turn], pauses: &[u64], evidence: &mut Evidence) -> Result<Vec<Turn>, Code> {
    let solos = solo(samples, turns);
    let people = turns.iter().map(|t| t.speaker).collect::<BTreeSet<_>>().len();
    let mut references = Vec::new();
    for &t in &solos {
        let ms = t.end_ms - t.start_ms;
        if ms >= 800 {
            let mid = t.start_ms + ms / 2;
            let audio = clip(samples, (t.start_ms + 80).max(mid.saturating_sub(2000)), (t.end_ms - 80).min(mid + 2000));
            references.push((t, reader.listening()?.embedding(audio)?));
        }
    }
    let mut corrections = Vec::new();
    for parent in solos {
        let replies = split(parent, pauses);
        let single = replies.len() == 1;
        let before = corrections.len();
        for part in replies {
            let ms = part.end_ms - part.start_ms;
            if ms < 300 || single && ms > 1000 { continue }
            let (a, b) = if single { context(part, turns, (samples.len() / PER_MS) as u64) } else { (part.start_ms, part.end_ms) };
            let audio = clip(samples, a, b);
            if audio.len() > meetings_wire::MAX_SAMPLES { continue }
            let probe = reader.listening()?.embedding(audio)?;
            if let Some(speaker) = identify(&probe, parent, &references, people).filter(|&s| s != parent.speaker) {
                corrections.push(Turn { speaker, ..part });
            }
        }
        if corrections.len() != before || parent.end_ms - parent.start_ms < 750 {
            evidence.uncertain.insert(parent.speaker);
            continue;
        }
        // A speaker may hold the floor for many seconds. Use disjoint samples
        // of up to four seconds, like the reference above. A pause or an ASR
        // line break is never a new vote, and no sample can vote twice.
        let Some(voice) = evidence.labels.get(&parent.speaker).cloned() else { continue };
        for range in super::parts(parent.start_ms as usize..parent.end_ms as usize, 4000) {
            let (a, b) = (range.start as u64, range.end as u64);
            let sound = reader.listening()?.embedding(clip(samples, a, b))?;
            evidence.record(&voice, origin + a, origin + b, sound);
        }
    }
    Ok(corrections)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(speaker: u32, start_ms: u64, end_ms: u64) -> Turn { Turn { speaker, start_ms, end_ms } }

    #[test]
    fn continuous_sound_can_bridge_a_detector_gap_but_never_an_interruption() {
        let mut samples = vec![0.1; 240 * FRAME];
        let turns = [turn(7, 0, 1000), turn(7, 1150, 2400)];
        assert_eq!(solo(&samples, &turns), [turn(7, 0, 2400)]);
        assert_eq!(solo(&samples, &[turn(7, 0, 2400), turn(9, 1000, 1150)]), turns);
        samples[105 * FRAME..110 * FRAME].fill(0.);
        assert_eq!(solo(&samples, &turns), turns);
    }

    #[test]
    fn brief_probes_do_not_get_context_from_another_speaker_or_an_overlap() {
        let short = turn(2, 900, 1300);
        assert_eq!(context(short, &[short], 1400), (740, 1400));
        assert_eq!(context(short, &[turn(8, 0, 830), short, turn(8, 1310, 1800)], 1800), (830, 1310));
        assert_eq!(context(short, &[turn(8, 0, 900), turn(2, 0, 1600)], 1800), (900, 1300));
    }

    #[test]
    fn a_short_reply_never_supplies_its_own_reference_or_breaks_a_tie() {
        let parent = turn(2, 0, 5000);
        let mut refs = vec![(parent, vec![1., 0.]), (turn(8, 6000, 9000), vec![1., 0.])];
        assert_eq!(identify(&[1., 0.], parent, &refs, 2), None);
        refs.push((turn(2, 10000, 12000), vec![0., 1.]));
        assert_eq!(identify(&[1., 0.], parent, &refs, 2), Some(8));
        assert_eq!(identify(&[0.71, 0.70], parent, &refs, 2), None);
        assert_eq!(split(parent, &[150, 1800, 4950]), [turn(2, 0, 1800), turn(2, 1800, 5000)]);
    }
}
