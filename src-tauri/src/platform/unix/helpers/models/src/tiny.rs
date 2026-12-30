//! Telegram's en-es-it-pt pack and TinyLID, loaded only from the app's verified descriptors.

use crate::words::Recognition;
use flate2::bufread::GzDecoder;
use meetings_wire::{language::Guard, Language, Tuning, Word, FIRST_MODEL_FD, SAMPLE_RATE};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    os::fd::FromRawFd,
};
use tinyasr::{lid, Files, Models, Transcription, DEFAULT_CONTEXT_SCORE};

pub struct Model {
    speech: Models,
    detector: lid::Model,
    guard: Guard,
}

// Neither a gzip header nor the stream can increase the allocation. Require a single
// complete member with a valid trailer and exactly the expected number of bytes.
fn unpack(reader: impl BufRead, size: usize) -> Option<Vec<u8>> {
    let mut gzip = GzDecoder::new(reader);
    let mut data = vec![0; size];
    gzip.read_exact(&mut data).ok()?;
    if gzip.read(&mut [0]).ok()? != 0 || !gzip.into_inner().fill_buf().ok()?.is_empty() {
        return None;
    }
    Some(data)
}

fn weights(index: i32, compressed: u64, size: usize) -> Option<Vec<u8>> {
    // SAFETY: the TinyASR mode owns these three distinct descriptors, each consumed once.
    let file = unsafe { File::from_raw_fd(FIRST_MODEL_FD + index) };
    if file.metadata().ok()?.len() != compressed { return None }
    unpack(BufReader::new(file), size)
}

impl Model {
    pub fn load() -> Option<Box<Self>> {
        let mut speech = Models::load(Files {
            asr: &weights(0, 32_201_841, 36_923_569)?,
            vad: &weights(4, 1_936_861, 2_204_103)?,
        }).ok()?;
        speech.set_threads(4);
        let mut detector = lid::Model::from_bytes(&weights(5, 3_877_996, 4_443_098)?).ok()?;
        detector.set_threads(2);
        Some(Box::new(Self { speech, detector, guard: Guard::default() }))
    }

    // The helper's Silero pass already removed noise. Keep both probabilities so the
    // meeting's guard can distinguish a close result from a clear change of language.
    fn scores(&self, allowed: &[String], samples: &[f32]) -> Vec<(String, f32)> {
        let codes: Vec<_> = allowed.iter().map(String::as_str).collect();
        let scores = self.detector.predict_parallel(samples, lid::Mode::Fast);
        self.detector.languages().iter().zip(self.detector.restrict(&scores, &codes))
            .filter(|(code, _)| allowed.contains(code))
            .map(|(code, score)| (code.clone(), score))
            .collect()
    }

    // Provisional readings reuse the current language, or predict one without changing the guard.
    fn language(&mut self, language: Language, samples: &[f32], provisional: bool) -> Option<String> {
        let allowed = language.allowed();
        if let Some(code) = self.guard.current().filter(|code| provisional && allowed.iter().any(|candidate| candidate == code)) {
            return Some(code.to_owned());
        }
        let scores = if allowed.len() > 1 { self.scores(&allowed, samples) } else { Vec::new() };
        if provisional {
            return Guard::default().choose(&allowed, &scores, 0.);
        }
        self.guard.choose(&allowed, &scores, samples.len() as f32 / SAMPLE_RATE as f32)
    }

    pub fn recognize(&mut self, language: Language, samples: &[f32], prompt: &str, tuning: Option<Tuning>) -> Option<Recognition> {
        let language = self.language(language, samples, tuning.is_none())?;
        let beam = tuning.map_or(1, |t| usize::from(t.beam.max(1)));
        let mut reading = Transcription::new(&self.speech, &language, beam).ok()?;
        if !prompt.is_empty() {
            let phrases: Vec<_> = prompt.split(", ").collect();
            reading.set_context_phrases(&phrases, DEFAULT_CONTEXT_SCORE);
        }
        reading.push(samples);
        reading.finish();
        let ms = |seconds: f32| (seconds * 1000.0).round() as u64;
        let words: Vec<_> = reading.flatten().map(|word| Word { text: word.text, start_ms: ms(word.start), end_ms: ms(word.end) }).collect();
        let text = words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ");
        Some(Recognition { language, text, words })
    }
}

#[cfg(test)]
mod tests {
    use super::unpack;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    #[test]
    fn a_pack_has_one_complete_member_of_exactly_the_expected_size() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(b"hello").unwrap();
        let mut bytes = encoder.finish().unwrap();
        assert_eq!(unpack(&bytes[..], 5).unwrap(), b"hello");
        assert!(unpack(&bytes[..], 4).is_none());
        assert!(unpack(&bytes[..], 6).is_none());
        assert!(unpack(&bytes[..bytes.len() - 1], 5).is_none());
        bytes.push(0);
        assert!(unpack(&bytes[..], 5).is_none());
    }
}
