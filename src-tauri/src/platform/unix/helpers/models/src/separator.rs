//! The two people talking at once, on separate tracks. Only the caller can assign them to speakers.

use crate::onnx::Session;

fn energy(samples: &[f32]) -> f64 {
    samples.iter().map(|&x| f64::from(x).powi(2)).sum()
}

/// Conv-TasNet (Libri2Mix, 16 kHz) returns two consecutive tracks with arbitrary gain.
/// Match their combined energy to the input, preserving the quieter voice's relative level.
pub fn tracks(model: &mut Session, mix: &mut [f32]) -> Option<[Vec<f32>; 2]> {
    let n = mix.len();
    let [mut tracks] = model.run(c"mixture", &[1, n as i64], mix, [(c"sources", [1, 2, n])]).ok()?;
    scale(&mut tracks, energy(mix))?;
    let second = tracks.split_off(n);
    Some([tracks, second])
}

pub fn unit(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    scale(&mut vector, 1.0)?;
    Some(vector)
}

fn scale(values: &mut [f32], target: f64) -> Option<()> {
    let gain = (target / energy(values)).sqrt();
    if !gain.is_finite() || gain <= 0.0 {
        return None;
    }
    for x in values {
        *x = (f64::from(*x) * gain) as f32;
        if !x.is_finite() {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tracks_keep_the_same_gain_and_silence_has_no_voice() {
        let mut tracks = [30_000.0, 0.0, 0.0, -40_000.0];
        scale(&mut tracks, energy(&[0.5, 0.0])).unwrap();
        assert_eq!(tracks, [0.3, 0.0, 0.0, -0.4]);
        assert_eq!(unit(vec![3.0, -4.0]).unwrap(), [0.6, -0.8]);
        assert!(unit(vec![0.0; 256]).is_none());
        assert!(unit(vec![f32::INFINITY]).is_none());
        assert!(scale(&mut tracks, 0.0).is_none());
    }
}
