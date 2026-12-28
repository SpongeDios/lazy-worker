//! Parakeet TDT 0.6B v3 (NVIDIA, 25 European languages) through sherpa-onnx: the speech model of a device with no graphics
//! card for Whisper. It finds the language of each chunk by itself and writes punctuation, and takes no words of the person.

use crate::words::{join, Recognition};
use meetings_wire::{Word, SAMPLE_RATE};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};

pub struct Model(OfflineRecognizer);

/// The model's files, by the name that opens each.
pub struct Files {
    pub encoder: String,
    pub decoder: String,
    pub joiner: String,
    pub tokens: String,
}

impl Model {
    pub fn load(files: Files, threads: i32) -> Option<Self> {
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig { encoder: Some(files.encoder), decoder: Some(files.decoder), joiner: Some(files.joiner) };
        config.model_config.tokens = Some(files.tokens);
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = threads;
        OfflineRecognizer::create(&config).map(Self)
    }

    pub fn recognize(&self, samples: &[f32]) -> Option<Recognition> {
        let stream = self.0.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.0.decode(&stream);
        let heard = stream.get_result()?;
        let words = words(&heard.tokens, &heard.timestamps.unwrap_or_default(), &heard.durations.unwrap_or_default());
        Some(Recognition { text: heard.text.trim().to_owned(), words })
    }
}

/// The words of the pieces that the model says. `starts` and `lengths` are in seconds, one for each piece. No words when the
/// times do not match the pieces.
fn words(pieces: &[String], starts: &[f32], lengths: &[f32]) -> Vec<Word> {
    if pieces.len() != starts.len() {
        return Vec::new();
    }
    let ms = |seconds: f32| (seconds.max(0.0) * 1000.0).round() as u64;
    join(pieces.iter().enumerate().map(|(at, piece)| {
        let start = ms(starts[at]);
        (piece.as_bytes().to_vec(), start, start + lengths.get(at).map_or(0, |length| ms(*length)))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_join_into_words_with_their_times() {
        let pieces = [" H", "ola", ",", " bu", "enos"].map(str::to_owned);
        let words = words(&pieces, &[0.64, 0.96, 1.28, 1.52, 1.68], &[0.08, 0.08, 0.0, 0.08, 0.16]);
        let read: Vec<_> = words.iter().map(|word| (word.text.as_str(), word.start_ms, word.end_ms)).collect();
        assert_eq!(read, [("Hola,", 640, 1280), ("buenos", 1520, 1840)]);
    }

    #[test]
    fn times_that_do_not_match_give_no_words() {
        assert!(words(&[" a".to_owned()], &[], &[]).is_empty());
    }
}
