//! Reproducible cuts of the pinned public P1 recordings. Never read recordings kept by a dev build.
use super::{score::MAX_PEOPLE, *};
use crate::meetings::transcribe::{
    attribution::{ami, ami_mix},
    real_tests::fixture,
};
use serde::Deserialize;

const RATE: usize = SAMPLE_RATE as usize;

// Real conversations, controlled mixtures of the same words, and a Spanish call over two different channels.
pub const CORE: &[&str] = &[
    "ami-90-120",
    "ami-391-426",
    "ami-391-476",
    "ami-635-655",
    "ami-0-155",
    "ami-50-180",
    "ami-864-904",
    "ami-780-880",
    "silence",
    "es",
    "es-headset",
    "es-call",
];
pub const OVERLAP: &[&str] = &["mix-host", "mix-solo", "mix-pair", "mix-trio", "ami-495-525", "ami-675-705", "ami-574-646"];

pub const SCENARIOS: &[&str] = &["ideal-es", "ideal-en", "typical-es", "typical-en", "chaos-es", "chaos-en"];

pub fn recorded(name: &str) -> bool {
    name == "synth" || SCENARIOS.contains(&name)
}

pub fn suggests(name: &str) -> bool {
    recorded(name) || matches!(name, "ami-391-426" | "ami-391-476" | "mix-host" | "mix-solo" | "mix-pair" | "mix-trio")
}

pub struct Case {
    pub name: String,
    pub language: SpokenLanguage,
    pub remote: Vec<f32>,
    pub microphone: Vec<f32>,
    pub reference: Vec<Reference>,
    pub schedule: Option<Schedule>,
}

#[derive(Deserialize)]
pub struct Schedule {
    /// How many independent inputs are audible per 20 ms, available only for isolated tracks.
    pub activity: Vec<usize>,
    pub active: Vec<u32>,
    #[serde(skip)]
    pub sources: Vec<PathBuf>,
    pub sightings: [u64; 3],
    pub slides: [u64; 2],
}

pub fn cache() -> PathBuf {
    std::env::var_os("P1_DATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/lazy-worker-poc/data"))
}

pub fn load(name: &str) -> Case {
    let cache = cache();
    if matches!(name, "es" | "es-call" | "es-headset") {
        return spanish(&cache, name);
    }
    let audio = crate::platform::fake::wav_samples(&fixture(&cache, "en-ami.wav"));
    if name.starts_with("mix-") {
        return mix(&cache, name, &audio);
    }
    let (start, end) = match name {
        "full" => (0, audio.len().div_ceil(RATE)),
        "silence" => (864, 904),
        _ => {
            let (a, b) = name.strip_prefix("ami-").and_then(|part| part.split_once('-')).expect("expected ami-START-END in whole seconds");
            (a.parse::<usize>().expect("start second"), b.parse::<usize>().expect("end second"))
        }
    };
    assert!(start < end && end <= audio.len().div_ceil(RATE), "outside AMI ES2004a");
    let mut reference = ami(&fixture(&cache, "en-ami.turns.json"), start, end);
    assert!(!reference.is_empty(), "no annotated words in the requested window");
    let padding = if name == "silence" { 30 } else { 0 };
    let mut remote = vec![0.; padding * RATE];
    remote.extend_from_slice(&audio[start * RATE..(end * RATE).min(audio.len())]);
    for word in &mut reference {
        word.from_ms += padding as u64 * 1000;
        word.to_ms += padding as u64 * 1000;
    }
    Case { name: name.into(), language: SpokenLanguage::En, remote, microphone: vec![], reference, schedule: None }
}

/// Three single-speaker AMI cuts (C, B, D), exactly the same samples at the same gain in every mix.
fn mix(cache: &Path, name: &str, audio: &[f32]) -> Case {
    let (clips, expected_peak): (&[_], _) = match name {
        "mix-host" => (&[(851, 861, 0)], 1),
        "mix-solo" => (&[(851, 861, 0), (118, 128, 12), (505, 515, 24)], 1),
        "mix-pair" => (&[(851, 861, 0), (118, 128, 0), (505, 515, 12)], 2),
        "mix-trio" => (&[(851, 861, 0), (118, 128, 0), (505, 515, 0)], 3),
        _ => panic!("unknown controlled mix"),
    };
    let length = clips.iter().map(|(start, end, at)| at + end - start).max().unwrap();
    let mut remote = vec![0.; length * RATE];
    for &(start, end, at) in clips {
        for (out, source) in remote[at * RATE..].iter_mut().zip(&audio[start * RATE..end * RATE]) {
            *out += source / 3.;
        }
    }
    let reference = ami_mix(&fixture(cache, "en-ami.turns.json"), clips);
    let peak = reference.iter().map(|w| w.simultaneous).max().unwrap();
    assert_eq!(peak, expected_peak);
    Case { name: name.into(), language: SpokenLanguage::En, remote, microphone: vec![], reference, schedule: None }
}

#[derive(Deserialize)]
struct Utterance {
    speaker: String,
    start: f64,
    end: f64,
    text: String,
    #[serde(default)]
    marks: Vec<(usize, u64)>,
}

impl Utterance {
    fn reference(&self, speaker: usize, from_ms: u64, to_ms: u64) -> Vec<Reference> {
        let tokens = words(&self.text);
        let short = tokens.len() <= 3 || self.end - self.start <= 1.5;
        tokens.into_iter().map(|word| Reference { speaker, word, from_ms, to_ms, short, simultaneous: 0, ambiguous: false }).collect()
    }
}

/// Unmarked words keep the full utterance interval. Never interpolate times from a word count.
pub fn synthesized(name: &str, report: &Path, reports: &mut Vec<Value>) -> Case {
    use sha2::{Digest, Sha256};
    #[derive(Deserialize)]
    struct Script {
        cues: Vec<Utterance>,
        #[serde(flatten)]
        schedule: Schedule,
    }
    let reference = std::fs::read(report.with_extension("reference.json")).expect("use npm run test:voices to prepare the call");
    let Script { cues: rows, mut schedule } = serde_json::from_slice(&reference).unwrap();
    let activity = &schedule.activity;
    let people = if name == "synth" { 3 } else { 5 };
    if full_pass() {
        schedule.sources = (0..people).map(|i| report.with_extension(format!("source-{i}.wav"))).collect();
    }
    let language = if name.ends_with("-en") { SpokenLanguage::En } else { SpokenLanguage::Es };
    let wav = std::fs::read(report.with_extension("wav")).unwrap();
    let remote = crate::platform::fake::wav_samples(&wav);
    let duration_ms = audio_ms(&remote);
    assert_eq!(remote.len(), activity.len() * (RATE / 50));
    assert_eq!(schedule.active.len(), activity.len());
    for (&mask, &count) in schedule.active.iter().zip(activity) {
        assert_eq!(mask >> people, 0);
        assert_eq!(mask.count_ones() as usize, count);
    }
    assert!(schedule.sightings.windows(2).all(|w| w[0] < w[1]));
    assert!(schedule.sightings.iter().chain(&schedule.slides).all(|&ms| ms < duration_ms && ms % 20 == 0));
    let mut active_ms = vec![0; people + 1];
    for &speakers in activity {
        active_ms[speakers] += 20;
    }
    let mut reference = Vec::new();
    for row in &rows {
        let speaker: usize = row.speaker.parse().unwrap();
        assert!(speaker < people && 0. <= row.start && row.start < row.end && row.end <= duration_ms as f64 / 1000.);
        let mut line = row.reference(speaker, (row.start * 1000.).round() as u64, (row.end * 1000.).round() as u64);
        for &(index, time) in &row.marks {
            let word = &mut line[index];
            assert!((word.from_ms..word.to_ms).contains(&time));
            word.from_ms = time;
            word.to_ms = time;
        }
        if let [word] = line.as_mut_slice() {
            let mid = (row.start + row.end) / 2.;
            word.from_ms = (mid * 1000.).round() as u64;
            word.to_ms = word.from_ms;
        }
        for word in line.iter_mut().filter(|word| word.from_ms == word.to_ms) {
            word.simultaneous = activity[word.from_ms as usize / 20];
            word.ambiguous = rows
                .iter()
                .any(|other| other.speaker != row.speaker && other.start < row.end && row.start < other.end && words(&other.text).contains(&word.word));
        }
        reference.extend(line);
    }
    reference.sort_by_key(|word| word.from_ms);
    assert!((0..people).all(|person| reference.iter().any(|w| w.speaker == person)));
    if name.starts_with("chaos-") {
        assert_eq!(duration_ms, 62_000);
        for person in 0..people {
            assert!(reference.iter().any(|w| w.speaker == person && w.simultaneous == people), "missing participant in the five-way exchange");
        }
    } else if name.starts_with("ideal-") {
        assert!(activity.iter().all(|&n| n <= 1), "the ordered control must be free of overlap");
    } else {
        assert!(reference.iter().any(|w| w.simultaneous >= 3), "expected a marked word during three-way overlap");
    }
    reports.push(json!({"case": "synthetic-audio", "input": name, "sha256": format!("{:x}", Sha256::digest(&wav)), "turns": rows.len(),
        "sightings_ms": schedule.sightings, "slides_ms": schedule.slides,
        "two_voices_ms": active_ms[2], "three_voices_ms": active_ms[3], "ms_by_active_voices": active_ms}));
    Case { name: name.into(), language, remote, microphone: vec![], reference, schedule: Some(schedule) }
}

/// Real Spanish speech, arranged as a conversation. The same three people speak twice. The first reply lasts 1.12 s.
/// The public labels identify an utterance, so a word may align anywhere inside it. Never invent word timestamps.
fn spanish(cache: &Path, name: &str) -> Case {
    let rows: Vec<Utterance> = serde_json::from_slice(&fixture(cache, "es-voxpopuli.segments.json")).unwrap();
    let audio = crate::platform::fake::wav_samples(&fixture(cache, "es-voxpopuli.wav"));
    let mut remote = Vec::new();
    let mut microphone = Vec::new();
    let mut reference = Vec::new();
    let mut people = BTreeMap::new();
    for index in [17, 27, 15, 28, 6, 48] {
        let row = &rows[index];
        let next = people.len();
        let speaker = *people.entry(&row.speaker).or_insert(next);
        let sample = |s: f64| (s * RATE as f64).round() as usize;
        let clip = &audio[sample(row.start)..sample(row.end)];
        let at = remote.len() + RATE / 2;
        remote.resize(at + clip.len(), 0.);
        if name == "es-headset" {
            microphone.resize(remote.len(), 0.);
        }
        let channel = if name == "es-headset" && speaker == 0 { &mut microphone } else { &mut remote };
        channel[at..].copy_from_slice(clip);
        reference.extend(row.reference(speaker, at as u64 / 16, remote.len() as u64 / 16));
    }
    assert_eq!(people.len(), 3);
    if name == "es-call" {
        remote = opus(&remote);
    }
    Case { name: name.into(), language: SpokenLanguage::Es, remote, microphone, reference, schedule: None }
}

/// The P1 call codec. Only a public splice goes through these two local commands.
fn opus(samples: &[f32]) -> Vec<f32> {
    let temp = Folder(crate::test_support::fresh_path("lw-voice-opus"));
    std::fs::create_dir_all(&temp.0).unwrap();
    let wav = temp.0.join("call.wav");
    let compressed = temp.0.join("call.ogg");
    std::fs::write(&wav, crate::platform::fake::wav(samples)).unwrap();
    let ffmpeg = |input: &Path, args: &[&str], output: &Path| {
        let status = crate::spawn::command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(input)
            .args(args)
            .arg(output)
            .status()
            .expect("es-call requires ffmpeg with libopus");
        assert!(status.success(), "ffmpeg failed on the public Spanish fixture");
    };
    ffmpeg(&wav, &["-c:a", "libopus", "-b:a", "20k", "-application", "voip"], &compressed);
    let raw = temp.0.join("call.pcm");
    ffmpeg(&compressed, &["-ar", "16000", "-f", "s16le"], &raw);
    let data = std::fs::read(raw).unwrap();
    assert_eq!(data.len(), 2 * samples.len(), "Opus changed the reference clock");
    data.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.).collect()
}

/// Existing LW_VOICES_DIR input: one public WAV and a word TSV per meeting. Do not print filenames, labels or words.
pub fn custom(dir: &Path) -> Vec<Case> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .expect("public WAV directory")
        .map(|e| e.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no WAV files in LW_VOICES_DIR");
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let bytes = std::fs::read(path).unwrap();
            assert!(
                bytes.len() > 44 && &bytes[36..40] == b"data" && bytes[20..24] == [1, 0, 1, 0] && bytes[34..36] == [16, 0],
                "expected a mono PCM16 WAV with a 44-byte header"
            );
            let remote = crate::platform::fake::wav_samples(&bytes);
            let mut ids = BTreeMap::new();
            let mut reference = Vec::new();
            let text = std::fs::read_to_string(path.with_extension("words.tsv")).expect("missing .words.tsv");
            for line in text.lines() {
                let mut cells = line.splitn(4, '\t');
                let mut next = || cells.next().expect("expected start, end, speaker and word");
                let start = next().parse::<f64>().expect("start seconds");
                let end = next().parse::<f64>().expect("end seconds");
                let id = next().trim();
                assert!(!id.is_empty() && 0.0 <= start && start <= end && end <= remote.len() as f64 / RATE as f64, "invalid speaker or word times");
                let time = ((start + end) * 500.).round() as u64;
                let next_id = ids.len();
                let speaker = *ids.entry(id).or_insert(next_id);
                assert!(speaker < MAX_PEOPLE, "too many reference speakers for exact assignment");
                reference.extend(words(next()).into_iter().map(|word| Reference {
                    speaker,
                    word,
                    from_ms: time,
                    to_ms: time,
                    short: false,
                    simultaneous: 0,
                    ambiguous: false,
                }));
            }
            assert!(!reference.is_empty(), "empty word reference");
            reference.sort_by_key(|word| word.from_ms);
            Case { name: format!("custom-{index}"), language: SpokenLanguage::En, remote, microphone: vec![], reference, schedule: None }
        })
        .collect()
}
