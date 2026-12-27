//! What stands for Whisper on Windows, where this program has only Parakeet: a model that never loads.

use meetings_wire::{Phrase, Tuning};

pub enum Model {}

impl Model {
    pub fn load(_: String) -> Option<Self> {
        None
    }

    pub fn decode(&mut self, _: &str, _: &[f32], _: bool, _: &str, _: Tuning) -> Result<Vec<Phrase>, &'static str> {
        match *self {}
    }

    pub fn language_scores(&mut self, _: &[String], _: &[f32]) -> Vec<(String, f32)> {
        match *self {}
    }
}
