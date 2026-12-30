//! Replay fixed window observations or use only what the native helper actually read.
use super::*;
use crate::{
    meetings::screens::{
        reading,
        tests::presentation::{self, Slide},
    },
    platform::meeting_screen::{Layout, Look, Rect, Text},
};
use sha2::{Digest, Sha256};

pub const HOST: &str = "Rosa Vega";

type Suggestions = (BTreeMap<String, crate::meetings::vault::Proposal>, Vec<&'static str>);

pub struct Window {
    pub program: String,
    labels: Vec<Option<String>>,
    scripted: bool,
}

fn label(program: &str, frame: &Look) -> Option<String> {
    if program != "slack" {
        return reading::highlighted_name(frame);
    }
    // Huddle membership is not a speaking event. The simulator provides a tile, Vision still has to read it.
    assert_eq!(frame.layout, Layout::Other);
    assert!(reading::highlighted_name(frame).is_none());
    let tile = frame.highlight?;
    frame.texts.iter().find_map(|line| {
        let (x, y) = line.rect.center();
        tile.contains(x, y).then(|| reading::clean_name(&line.text)).flatten()
    })
}

pub fn load(program: Option<&str>) -> Vec<Window> {
    let folder = Folder(crate::test_support::fresh_path("lw-windows"));
    let frames = crate::platform::voice_windows(&folder.0, program);
    assert_eq!(frames.len(), if program.is_some() { 1 } else { 4 });
    frames
        .into_iter()
        .map(|(program, frames)| {
            let labels: Vec<_> = frames.iter().map(|f| label(&program, f)).collect();
            assert_eq!(labels.len(), 8, "missing simulated frames");
            Window { program, labels, scripted: false }
        })
        .collect()
}

/// A fixed OCR trace keeps the policy tests independent of Vision, Swift and the user's meeting clients.
pub fn scripted(filter: Option<&str>) -> Vec<Window> {
    [("teams", Layout::Teams), ("meet", Layout::Meet), ("zoom", Layout::Zoom), ("slack", Layout::Other)]
        .into_iter()
        .filter(|(program, _)| filter.is_none_or(|name| *program == name))
        .map(|(program, layout)| {
            let names = ["Rosa Vega (Host)", "Alan Soto", "Marta Ruiz", "Vera Luna (You)"];
            let texts = names
                .iter()
                .enumerate()
                .map(|(index, name)| Text { text: (*name).into(), rect: Rect::new(0.01 + 0.2 * index as f32, 0.7, 0.16, 0.04) })
                .collect();
            let mut look = Look { layout, frame: 0, width: 1080, height: 640, texts, tiles: vec![], faces: vec![], highlight: None };
            let labels = [Some(0), Some(1), Some(2), None, Some(3), Some(4), Some(0), Some(0)].map(|active| {
                look.highlight = active.map(|i| Rect::new(0.2 * i as f32, 0.4, 0.2, 0.4));
                label(program, &look)
            });
            Window { program: program.into(), labels: labels.to_vec(), scripted: true }
        })
        .collect()
}

/// Export only pictures reopened from the vault. Every run verifies the bytes, but only the first writes the shared files.
pub fn evidence(pictures: Vec<Slide>, out: Option<&Path>, speech: Option<(&[Reference], &Voices)>) -> Value {
    let dir = out.map(|path| path.with_extension("slides"));
    if let Some(path) = &dir {
        std::fs::create_dir(path).expect("use a new path for the slide evidence");
    }
    let mut slides = Vec::new();
    for picture in pictures {
        let file = format!("{:02}.webp", picture.info.id);
        if let Some(path) = &dir {
            std::fs::write(path.join(&file), &picture.bytes).unwrap();
        }
        let mut slide = json!({"file": file, "picture": picture.info, "speaking": picture.speaker,
            "sha256": format!("{:x}", Sha256::digest(&picture.bytes))});
        if let Some((reference, voices)) = speech {
            let ms = picture.info.at_ms;
            let person = reference.iter().find(|w| w.from_ms <= ms && ms < w.to_ms).expect("a speaker at the slide").speaker;
            let speaker = picture.speaker.as_deref().map(|id| voices.resolve(id));
            slide["reference_person"] = json!(person);
            slide["speaking"] = json!(speaker);
            slide["named"] = json!(speaker.is_some_and(|id| voices.names.contains_key(id) || voices.proposals.contains_key(id)));
        }
        slides.push(slide);
    }
    json!({"source": "demo-window", "requests": ["declined", "accepted"], "slides": slides})
}

impl Window {
    /// Every partition of three turns, including the correctly separated control. Only the first speaker's tile lights up.
    pub fn replies(&self, reports: &mut Vec<Value>, failures: &mut Vec<String>) {
        for initial in [[0, 0, 0], [0, 0, 1], [0, 1, 0], [0, 1, 1], [0, 1, 2]] {
            for confirm in [false, true] {
                let result = tests::short_replies(initial, confirm, HOST, |naming, id| {
                    for (time, index) in [(500, 0), (4500, 6), (8500, 7)] {
                        self.sight(naming, id, time, index);
                    }
                });
                let mut issues = Vec::new();
                if result.proposed_lines == 0 && !initial[1..].contains(&initial[0]) {
                    issues.push("no-proposal");
                }
                if result.proposed_lines > 1 {
                    issues.push("wrong-name-at-proposal");
                }
                if result.final_voices != 3 {
                    issues.push("missed-split");
                }
                if result.other_lines_named != 0 {
                    issues.push("wrong-name");
                }
                if !result.host_named {
                    issues.push("name-lost");
                }
                if result.confirmed != (confirm && result.proposed_lines > 0) || (result.saved_samples > 0) != result.confirmed {
                    issues.push("confirmation");
                }
                if result.mixed_sample {
                    issues.push("mixed-voiceprint");
                }
                if !issues.is_empty() {
                    let action = if confirm { "accept" } else { "pending" };
                    failures.push(format!("labels/{}/{}{}{}/{action}", self.program, initial[0], initial[1], initial[2]));
                }
                if initial == [0; 3] {
                    eprintln!("labels {} confirm={confirm} {result:?} {issues:?}", self.program);
                }
                reports.push(json!({"case": "labels", "platform": self.program, "source": self.source(), "initial": initial,
                    "confirm": confirm, "result": result, "issues": issues}));
            }
        }
    }

    pub fn layout(&self) -> Layout {
        match self.program.as_str() {
            "teams" => Layout::Teams,
            "meet" => Layout::Meet,
            "zoom" => Layout::Zoom,
            "slack" => Layout::Other,
            _ => unreachable!(),
        }
    }

    pub fn share(&self, out: Option<&Path>, reports: &mut Vec<Value>) -> Suggestions {
        let (result, pictures) = presentation::replay(self.layout(), |vault, id, naming| self.check(vault, id, naming));
        for (picture, voice) in pictures.iter().zip(["v2", "v3"]) {
            assert_eq!(picture.speaker.as_deref(), Some(voice), "picture drifted to another speaker's turn");
        }
        eprintln!("share {}: declined, then accepted, {} verified slides", self.program, pictures.len());
        let mut report = evidence(pictures, out, None);
        report["case"] = json!("share");
        report["platform"] = json!(self.program);
        reports.push(report);
        result
    }

    pub fn source(&self) -> &'static str {
        if self.scripted {
            "scripted-tile+text"
        } else if self.program == "slack" {
            "scripted-tile+ocr"
        } else {
            "border+ocr"
        }
    }

    pub fn sight(&self, naming: &Naming, id: &str, time: u64, index: usize) {
        if let Some(label) = &self.labels[index] {
            naming.sighted(id, time, label, &self.program);
        }
    }

    /// Rotate between three speakers. With simultaneous voices a highlighted participant must not win their votes.
    pub fn check(&self, vault: &Vault, id: &str, naming: &Naming) -> Suggestions {
        let mut issues = Vec::new();
        let expected = [Some(HOST), Some("Alan Soto"), Some("Marta Ruiz"), None, None, None, Some(HOST), Some(HOST)];
        if !self.labels.iter().map(Option::as_deref).eq(expected) {
            issues.push("tile-read");
        }
        let lines = [
            ("v1", 0, 4, "Can you share your screen?"),
            ("v1", 4, 12, "Please show both designs so we can compare them."),
            ("v2", 12, 24, "Here is the board with our plan."),
            ("v3", 24, 36, "Now we can see the meeting notes."),
            // A pair, all three voices, then a different pair. The tile stays on v1 for all three reads.
            ("v1", 36, 37, "Yes."),
            ("v2", 36, 37, "Wait."),
            ("v1", 40, 41, "Okay."),
            ("v2", 40, 41, "No."),
            ("v3", 40, 41, "Yes."),
            ("v2", 44, 45, "Yes."),
            ("v3", 44, 45, "Yes."),
            ("v4", 48, 72, "I will take the next question."),
        ];
        let segments = lines
            .into_iter()
            .enumerate()
            .map(|(i, (voice, start, end, text))| Segment {
                id: i as u64 + 1,
                start_ms: start * 1000,
                end_ms: end * 1000,
                speaker: Some(voice.into()),
                tentative: false,
                text: text.into(),
                model: None,
            })
            .collect::<Vec<_>>();
        for line in &segments {
            vault.append_segment(id, line).unwrap();
        }
        naming.heard(&Event::Segments { meeting: id.to_owned(), segments });
        for (i, frame) in [0, 6, 7, 1, 1, 1, 2, 2, 2, 0, 6, 7, 0, 1, 0, 1, 0, 1].into_iter().enumerate() {
            self.sight(naming, id, 750 + i as u64 * 4000, frame);
        }
        let voices = vault.voices(id).unwrap();
        for (voice, expected) in [("v1", HOST), ("v2", "Alan Soto"), ("v3", "Marta Ruiz")] {
            if !voices.proposals.get(voice).is_some_and(|p| p.name == expected && p.program == self.program && p.votes == 3 && p.of == 3) {
                issues.push("missing-or-wrong-proposal");
                break;
            }
        }
        if voices.proposals.len() > 3 || voices.proposals.keys().any(|id| !matches!(id.as_str(), "v1" | "v2" | "v3")) {
            issues.push("ambiguous-proposal");
        }
        if !voices.names.is_empty() || !vault.voiceprints(None).unwrap().is_empty() {
            issues.push("auto-confirmation");
        }
        if voices.proposals.contains_key("v1") {
            naming.reject(id, "v1").unwrap();
            self.sight(naming, id, 11_000, 0);
            if vault.voices(id).unwrap().proposals.contains_key("v1") {
                issues.push("rejected-name-returned");
            }
        }
        (voices.proposals, issues)
    }
}
