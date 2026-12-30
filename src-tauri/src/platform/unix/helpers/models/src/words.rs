//! What a speech model that answers with text and the moment of each word gives, and the phrases it makes.

use meetings_wire::{Phrase, Word, SAMPLE_RATE};

pub struct Recognition {
    pub language: String,
    pub text: String,
    /// Milliseconds from the start of the audio.
    pub words: Vec<Word>,
}

impl Recognition {
    /// The phrases of the text: cut at a pause and where the voice changes (`Phrase::split`).
    pub fn phrases(self, samples: usize, pause: u64, voice: impl Fn(u64, u64, Option<u32>) -> Option<u32>) -> Vec<Phrase> {
        let Self { language, text, mut words } = self;
        if text.is_empty() {
            return Vec::new();
        }
        let duration = samples as u64 * 1000 / u64::from(SAMPLE_RATE);
        for word in &mut words {
            word.start_ms = word.start_ms.min(duration);
            word.end_ms = word.end_ms.min(duration);
        }
        let (start_ms, end_ms) = words.first().zip(words.last()).map_or((0, duration), |(first, last)| (first.start_ms, last.end_ms));
        Phrase { start_ms, end_ms, text, language: Some(language), voice: None, words }.split(Some(pause), voice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start_ms: u64, end_ms: u64) -> Word {
        Word { text: text.into(), start_ms, end_ms }
    }

    #[test]
    fn turns_split_the_transcript_without_dropping_unaligned_words() {
        let recognition = Recognition { language: "es".into(), text: "Hola, uh mundo. Sí.".into(), words: vec![word("Hola,", 100, 300), word("mundo.", 400, 600), word("Sí.", 650, 1100)] };
        let phrases = recognition.phrases(SAMPLE_RATE as usize, 300, |start, _, _| Some(u32::from(start >= 650)));
        assert_eq!(phrases.len(), 2);
        assert_eq!((&*phrases[0].text, phrases[0].voice, phrases[0].end_ms), ("Hola, uh mundo.", Some(0), 600));
        assert_eq!((&*phrases[1].text, phrases[1].voice, phrases[1].end_ms), ("Sí.", Some(1), 1000));
    }
}
