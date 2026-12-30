//! Zero-lag projection of the actual ASR input onto the isolated, time-aligned sources.
//! The reference never selects a track. Only the earlier routing score determines its owner.
use super::MAX_PEOPLE;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const HOP: usize = 160; // render changes owner every 10 ms at 16 kHz
type Source = (usize, [f32; HOP]);

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(&x, &y)| f64::from(x) * f64::from(y)).sum()
}

// Fit all sources jointly so a correlation between two speakers does not count the same energy
// twice. Normalize each column, then solve the small Gram system by elimination. A near-dependent
// source (<0.1% independent power) makes this hop inconclusive. Leave its energy in the residual.
fn project(sources: &[Source], samples: &[f32], power: f64) -> Option<[f64; MAX_PEOPLE]> {
    let mut gram = [[0.; MAX_PEOPLE]; MAX_PEOPLE];
    let mut rhs = [0.; MAX_PEOPLE];
    let mut norms = [0.; MAX_PEOPLE];
    for (i, (_, x)) in sources.iter().enumerate() {
        norms[i] = dot(x, x).sqrt();
        if norms[i] < 1e-8 { return None }
        rhs[i] = dot(x, samples) / norms[i];
        for (j, (_, y)) in sources[..=i].iter().enumerate() {
            gram[i][j] = dot(x, y) / (norms[i] * norms[j]);
            gram[j][i] = gram[i][j];
        }
    }
    let mut gains = rhs;
    for i in 0..sources.len() {
        let pivot = gram[i][i];
        if pivot < 0.001 { return None }
        gains[i] /= pivot;
        for v in &mut gram[i] { *v /= pivot }
        let row = gram[i];
        for j in 0..sources.len() {
            if i == j { continue }
            let scale = gram[j][i];
            gains[j] -= scale * gains[i];
            for (v, x) in gram[j].iter_mut().zip(row) { *v -= scale * x }
        }
    }
    // Distribute the fitted power (including cross terms) in proportion to each fitted component.
    let explained = gains.iter().zip(rhs).map(|(a, b)| a * b).sum::<f64>().clamp(0., power);
    let sum = gains.iter().map(|g| g * g).sum::<f64>();
    let mut shares = [0.; MAX_PEOPLE];
    if sum > 0. {
        for (i, (person, _)) in sources.iter().enumerate() {
            shares[*person] = explained * gains[i].powi(2) / sum;
        }
    }
    Some(shares)
}

struct Fit {
    power: f64,
    sources: Option<[f64; MAX_PEOPLE]>,
}

#[derive(Default)]
struct Energy {
    power: f64,
    target: f64,
    bleed: f64,
    unassigned: f64,
    ambiguous_ms: usize,
}

impl Energy {
    fn add(&mut self, fit: &Fit, owner: Option<usize>) {
        self.power += fit.power;
        let Some(parts) = fit.sources else { self.ambiguous_ms += 10; return };
        let explained = parts.iter().sum::<f64>();
        if let Some(i) = owner {
            self.target += parts[i];
            self.bleed += explained - parts[i];
        } else {
            self.unassigned += explained;
        }
    }

    fn report(&self) -> Value {
        let share = |x: f64| (self.power > 0.).then(|| (x / self.power).clamp(0., 1.));
        json!({
            "target_share": share(self.target), "bleed_share": share(self.bleed), "unassigned_share": share(self.unassigned),
            "residual_share": share(self.power - self.target - self.bleed - self.unassigned), "ambiguous_ms": self.ambiguous_ms,
        })
    }
}

struct Crossing {
    inputs: Vec<Source>,
    outputs: BTreeMap<u32, Fit>,
}

pub(in crate::meetings::transcribe::voice_bench) struct Signal(BTreeMap<u64, Crossing>);

impl Signal {
    /// Retain only the audible inputs during crossings. Drop the full tracks before replay.
    pub fn new(active: &[u32], sources: Vec<Vec<f32>>) -> Self {
        assert!(sources.len() <= MAX_PEOPLE && sources.iter().all(|s| s.len() == active.len() * 2 * HOP));
        let mut windows = BTreeMap::new();
        for (frame, &mask) in active.iter().enumerate() {
            assert_eq!(mask >> sources.len(), 0);
            if mask.count_ones() < 2 { continue }
            for hop in [frame * 2, frame * 2 + 1] {
                let inputs = sources.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(i, s)| (i, s[hop * HOP..(hop + 1) * HOP].try_into().unwrap())).collect();
                windows.insert(hop as u64 * 10, Crossing { inputs, outputs: BTreeMap::new() });
            }
        }
        Self(windows)
    }

    /// Before batch padding, on the original meeting clock. Two padded clips of the same
    /// channel can share a hop. Count it once at the louder gain that reached the decoder.
    pub fn observe(&mut self, id: u32, start_ms: u64, samples: &[f32]) {
        assert!(start_ms.is_multiple_of(10) && samples.len().is_multiple_of(HOP));
        for (i, part) in samples.as_chunks::<HOP>().0.iter().enumerate() {
            let Some(window) = self.0.get_mut(&(start_ms + i as u64 * 10)) else { continue };
            let power = dot(part, part);
            assert!(power.is_finite());
            if power == 0. || window.outputs.get(&id).is_some_and(|old| old.power >= power) { continue }
            let sources = project(&window.inputs, part, power);
            window.outputs.insert(id, Fit { power, sources });
        }
    }

    pub fn report(&self, routing: &Value) -> Value {
        let owners: BTreeMap<_, _> = routing["channels"].as_array().unwrap().iter().map(|c| {
            (c["id"].as_u64().unwrap() as u32, c["person"].as_u64().map(|i| i as usize))
        }).collect();
        let mut total = Energy::default();
        let mut channels = BTreeMap::<u32, Energy>::new();
        let mut swaps = BTreeMap::new();
        let (mut reference, mut target, mut other, mut swapped) = (0, 0, 0, 0);
        for (&ms, window) in &self.0 {
            reference += 10 * window.inputs.len();
            let adjacent = &self.0[&(if ms.is_multiple_of(20) { ms + 10 } else { ms - 10 })];
            let mut dominant = BTreeMap::new();
            for (&id, fit) in &window.outputs {
                let owner = owners.get(&id).copied().flatten();
                total.add(fit, owner);
                channels.entry(id).or_default().add(fit, owner);
                // Match the fixture's 20 ms audibility gate, even though the route can switch
                // halfway through. Keep even faint leakage in the continuous power measurement.
                let power = fit.power + adjacent.outputs.get(&id).map_or(0., |a| a.power);
                if power < (2 * HOP) as f64 * (300_f64 / 32768.).powi(2) { continue }
                let (Some(person), Some(parts)) = (owner, fit.sources) else { continue };
                if let Some(heard) = parts.iter().position(|&p| p > 0.500001 * fit.power) {
                    if person == heard { target += 10 } else { other += 10 }
                    dominant.insert(person, heard);
                }
            }
            let mut exchanged = false;
            for (&a, &b) in &dominant {
                if a < b && dominant.get(&b) == Some(&a) {
                    swaps.entry((a, b)).or_insert((ms, 0)).1 += 10;
                    exchanged = true;
                }
            }
            swapped += usize::from(exchanged) * 10;
        }
        let swaps: Vec<_> = swaps.into_iter().map(|(pair, (first, ms))| json!({"people": pair, "first_ms": first, "ms": ms})).collect();
        let channels: Vec<_> = channels.into_iter().map(|(id, c)| {
            let mut row = c.report();
            row["id"] = json!(id);
            row["person"] = json!(owners.get(&id));
            row
        }).collect();
        json!({
            "mapping_tied": routing["mapping_tied"], "reference_ms": reference, "target_dominant_ms": target,
            "other_dominant_ms": other, "swap_ms": swapped, "swaps": swaps, "total": total.report(), "channels": channels,
        })
    }
}
