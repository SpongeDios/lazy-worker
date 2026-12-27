//! Whisper large-v3 turbo through whisper.cpp, on the graphics card of the device.

use meetings_wire::{no_speech, Phrase, Tuning, LOGPROB_THRESHOLD, NO_SPEECH_THRESHOLD};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// The temperature fallback of the reference (OpenAI `transcribe.py`, whisper.cpp `whisper-cli`): start at 0, add 0.2 up to
/// 1.0 while the text repeats itself (entropy under 2.4, whisper.cpp's stand-in for the compression ratio) or the model is
/// unsure of it (average log probability under -1.0). They are also whisper.cpp's defaults; set here so they never drift.
const TEMPERATURE_INC: f32 = 0.2;
const ENTROPY_THRESHOLD: f32 = 2.4;
/// The samples that greedy decoding draws when the fallback raises the temperature (`best_of`, 5 in the reference).
const BEST_OF: i32 = 5;
const WHISPER_THREADS: usize = 4;

pub struct Model {
    state: WhisperState,
    /// The end-of-text token: the special tokens start there.
    eot: i32,
}

impl Model {
    /// Loads the model from the file that `name` opens.
    pub fn load(name: String) -> Option<Self> {
        let mut parameters = WhisperContextParameters::default();
        parameters.flash_attn(true);
        let context = WhisperContext::new_with_params(name, parameters).ok()?;
        let eot = context.token_eot();
        Some(Self { state: context.create_state().ok()?, eot })
    }

    /// The words of `samples` in `language`, by its code.
    pub fn decode(&mut self, language: &str, samples: &[f32], quick: bool, prompt: &str, tuning: Tuning) -> Result<Vec<Phrase>, &'static str> {
        let code = whisper_rs::get_lang_id(language).and_then(whisper_rs::get_lang_str).ok_or("meetingsTranscribeFailed")?;
        decode_with(&mut self.state, self.eot, code, samples, quick, prompt, tuning)
    }

    /// The probability that the model gives each allowed language for this chunk (one pass of its language detection).
    pub fn language_scores(&mut self, allowed: &[String], samples: &[f32]) -> Vec<(String, f32)> {
        if self.state.pcm_to_mel(samples, WHISPER_THREADS).is_err() {
            return Vec::new();
        }
        let Ok((_, probabilities)) = self.state.lang_detect(0, WHISPER_THREADS) else { return Vec::new() };
        allowed
            .iter()
            .filter_map(|code| whisper_rs::get_lang_id(code).and_then(|id| probabilities.get(id as usize)).map(|p| (code.clone(), *p)))
            .collect()
    }
}

/// Marks that Whisper writes for what is not speech, in the brackets of `clean`.
const MARKS: [&str; 12] = [
    "blank_audio", "blank audio", "music", "música", "musica", "applause", "laughter", "silence", "noise", "inaudible",
    "speaking in foreign language", "foreign language",
];

/// `[BLANK_AUDIO]`, `[Music]` and `(applause)` are marks, not speech. A square bracket is never spoken, so a closed pair
/// goes with what is inside. A round bracket goes only when it holds one of the marks, so "ocho (8) personas" stays. A
/// bracket that does not close in the segment stays as it is.
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['[', '(']) {
        out.push_str(&rest[..at]);
        let (open, tail) = rest[at..].split_at(1);
        let close = if open == "[" { ']' } else { ')' };
        match tail.find(close) {
            Some(end) if open == "[" || MARKS.contains(&tail[..end].trim().to_lowercase().as_str()) => rest = &tail[end + 1..],
            _ => {
                out.push_str(open);
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `quick` is the provisional reading of a phrase that is still being said: one segment, no timestamps, greedy with one
/// decoder, so the decoder does the least work (the settings of whisper.cpp's `stream` example). A final reading decodes as
/// `tuning` says (`Tuning::FINAL`: beam search of 5). A non-empty `prompt` is the initial prompt of whisper.cpp
/// (`set_initial_prompt`): the words of the person, which bias the model toward their spelling. `eot` is the first special
/// token of the model: the tokens from it on are not words and do not count in a segment's average log probability.
fn decode_with(state: &mut WhisperState, eot: i32, language: &'static str, samples: &[f32], quick: bool, prompt: &str, tuning: Tuning) -> Result<Vec<Phrase>, &'static str> {
    // whisper-rs 0.16 sets `greedy.best_of` only for the greedy strategy: under beam search the fallback samples with one
    // decoder (whisper.cpp leaves it at -1, read as 1), where `whisper-cli` uses 5. The beam itself is the reference's.
    let strategy = if quick {
        SamplingStrategy::Greedy { best_of: 1 }
    } else if tuning.beam > 1 {
        SamplingStrategy::BeamSearch { beam_size: i32::from(tuning.beam), patience: -1.0 }
    } else {
        SamplingStrategy::Greedy { best_of: BEST_OF }
    };
    let mut params = FullParams::new(strategy);
    params.set_language(Some(language));
    params.set_n_threads(WHISPER_THREADS as i32);
    // Each chunk stands alone: what came before is not context, so one wrong chunk cannot start a loop (p1).
    params.set_no_context(true);
    params.set_translate(false);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_no_speech_thold(NO_SPEECH_THRESHOLD);
    params.set_temperature(0.0);
    // A provisional reading is replaced within seconds: one greedy decode, never the fallback's up to six (`stream` sets no
    // fallback either). The final reading keeps the reference's fallback.
    params.set_temperature_inc(if quick { 0.0 } else { TEMPERATURE_INC });
    params.set_entropy_thold(ENTROPY_THRESHOLD);
    params.set_logprob_thold(LOGPROB_THRESHOLD);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    // Only with words to give: whisper-rs keeps what it is given for the life of the program.
    if !prompt.is_empty() && !prompt.contains('\0') {
        params.set_initial_prompt(prompt);
    }
    if quick {
        params.set_single_segment(true);
        params.set_no_timestamps(true);
    }
    state.full(params, samples).map_err(|_| "meetingsTranscribeFailed")?;
    let mut phrases = Vec::new();
    for segment in state.as_iter() {
        let text = clean(&segment.to_str_lossy().map_err(|_| "meetingsTranscribeFailed")?);
        if text.is_empty() || no_speech(segment.no_speech_probability(), average_logprob(&segment, eot)) {
            continue;
        }
        phrases.push(Phrase {
            start_ms: segment.start_timestamp().max(0) as u64 * 10,
            end_ms: segment.end_timestamp().max(0) as u64 * 10,
            text,
            language: Some(language.to_owned()),
            voice: None,
        });
    }
    Ok(phrases)
}

/// The average log probability of the words of a segment (its tokens before the special ones), as the reference averages
/// it over the decoded text. A segment with no word tokens counts as unsure.
fn average_logprob(segment: &whisper_rs::WhisperSegment<'_>, eot: i32) -> f32 {
    let (mut sum, mut count) = (0.0f32, 0u32);
    for index in 0..segment.n_tokens() {
        let Some(token) = segment.get_token(index) else { continue };
        let data = token.token_data();
        if data.id < eot && data.plog.is_finite() {
            sum += data.plog;
            count += 1;
        }
    }
    if count == 0 { f32::NEG_INFINITY } else { sum / count as f32 }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn marks_go_and_speech_stays() {
        assert_eq!(clean("[BLANK_AUDIO]"), "");
        assert_eq!(clean(" [Music] Hola a todos (applause) y bienvenidos "), "Hola a todos y bienvenidos");
        assert_eq!(clean("[ Silence ]"), "");
        assert_eq!(clean("(Music)"), "");
    }

    #[test]
    fn a_spoken_aside_and_an_open_bracket_keep_their_words() {
        assert_eq!(clean("ocho (8) personas"), "ocho (8) personas");
        assert_eq!(clean("lo dijo (el director) ayer"), "lo dijo (el director) ayer");
        assert_eq!(clean("sigue (y no cierra"), "sigue (y no cierra");
        assert_eq!(clean("sigue [y no cierra"), "sigue [y no cierra");
        assert_eq!(clean("a (music) b (c"), "a b (c");
    }
}
