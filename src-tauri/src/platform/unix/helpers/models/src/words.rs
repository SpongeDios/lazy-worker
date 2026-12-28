//! What a speech model that answers with text and the moment of each word gives, and the phrases it makes.

use meetings_wire::{Phrase, Word, SAMPLE_RATE};

pub struct Recognition {
    pub text: String,
    /// Milliseconds from the start of the audio.
    pub words: Vec<Word>,
}

/// Joins the pieces that a model says into words: a piece that starts with a space starts a word. Each piece comes with
/// its text and when it starts and ends.
pub fn join(pieces: impl IntoIterator<Item = (Vec<u8>, u64, u64)>) -> Vec<Word> {
    // A letter may be cut in two pieces, so the bytes are read as text only once the word is whole.
    let mut words: Vec<(Vec<u8>, u64, u64)> = Vec::new();
    for (piece, start_ms, end_ms) in pieces {
        match words.last_mut() {
            Some(word) if !piece.starts_with(b" ") => {
                word.0.extend(piece);
                word.2 = word.2.max(end_ms);
            }
            _ => words.push((piece, start_ms, end_ms.max(start_ms))),
        }
    }
    words
        .into_iter()
        .map(|(text, start_ms, end_ms)| Word { text: String::from_utf8_lossy(&text).trim().to_owned(), start_ms, end_ms })
        .filter(|word| !word.text.is_empty())
        .collect()
}

impl Recognition {
    /// The phrases of the text: cut at a pause and where the voice changes (`Phrase::split`).
    pub fn phrases(self, language: Option<&str>, samples: usize, pause: u64, voice: impl Fn(u64, u64, Option<u32>) -> Option<u32>) -> Vec<Phrase> {
        let Self { text, mut words } = self;
        if text.is_empty() {
            return Vec::new();
        }
        let duration = samples as u64 * 1000 / u64::from(SAMPLE_RATE);
        for word in &mut words {
            word.start_ms = word.start_ms.min(duration);
            word.end_ms = word.end_ms.min(duration);
        }
        let (start_ms, end_ms) = words.first().zip(words.last()).map_or((0, duration), |(first, last)| (first.start_ms, last.end_ms));
        Phrase { start_ms, end_ms, text, language: language.map(str::to_owned), voice: None, words }.split(Some(pause), voice)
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
        let recognition = Recognition { text: "Hola, uh mundo. Sí.".into(), words: vec![word("Hola,", 100, 300), word("mundo.", 400, 600), word("Sí.", 650, 1100)] };
        let phrases = recognition.phrases(Some("es"), SAMPLE_RATE as usize, 300, |start, _, _| Some(u32::from(start >= 650)));
        assert_eq!(phrases.len(), 2);
        assert_eq!((&*phrases[0].text, phrases[0].voice, phrases[0].end_ms), ("Hola, uh mundo.", Some(0), 600));
        assert_eq!((&*phrases[1].text, phrases[1].voice, phrases[1].end_ms), ("Sí.", Some(1), 1000));
    }

    #[test]
    fn pieces_make_words_and_a_letter_cut_in_two_is_whole_again() {
        let pieces = [(" ma".into(), 0, 100), (b"\xc3".to_vec(), 100, 150), (b"\xb1ana".to_vec(), 150, 300), (",".into(), 300, 300), (" s".into(), 400, 450), ("í".into(), 450, 500), (" ".into(), 500, 500)];
        assert_eq!(join(pieces), [word("mañana,", 0, 300), word("sí", 400, 500)]);
    }
}
