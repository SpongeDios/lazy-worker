//! A scripted request to share a window, on the same meeting clock as the speaker turns.
//! The meeting, selection, privacy decisions, notification, codec and encrypted picture store are real.
//! The screen adapter, slide model and face scores are deterministic inputs.
use super::*;
use image::{imageops, Rgba, RgbaImage};

/// Only shipped demo pictures can be used here. No input path or access to the desktop.
fn slide_frame(frame: u64, source: &str) -> (Thumb, Picture) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/images/screens").join(source);
    let slide = image::open(path).unwrap().thumbnail(928, 576).to_rgba8();
    let mut window = RgbaImage::from_pixel(384, 216, Rgba([31, 32, 38, 255]));
    let small = imageops::thumbnail(&slide, 346, 164);
    imageops::overlay(&mut window, &small, 19, 48);
    let thumb = Thumb { frame, width: 384, height: 216, rgba: window.into_raw() };
    let cut = Picture { frame, width: slide.width(), height: slide.height(), rgba: slide.into_raw() };
    (thumb, cut)
}

/// The adapter only sends a cut after Keep. Delay delivery to prove its time is the original frame's.
fn present(f: &Fixture, at_ms: u64, frame: u64, source: &str) -> (Thumb, Picture) {
    let (preview, cut) = slide_frame(frame, source);
    *f.screens.replay_ms.lock().unwrap() = Some(at_ms);
    let mut messages = vec![Message::Frame(preview.clone())];
    messages.extend(answers(frame, Some(vec![])));
    f.screen.feed(messages);
    wait_for("the approved cut", || keeps(f).contains(&frame));
    *f.screens.replay_ms.lock().unwrap() = Some(at_ms + 700);
    f.screen.feed(vec![Message::Picture(cut.clone())]);
    wait_for("the saved picture", || {
        f.events.lock().unwrap().iter().any(|e| matches!(e, Event::Picture { meeting, picture } if meeting == &f.meeting && picture.at_ms == at_ms))
    });
    (preview, cut)
}

pub(crate) struct Slide {
    pub info: PictureInfo,
    pub bytes: Vec<u8>,
    pub speaker: Option<String>,
}

/// The same script runs on a virtual clock in replay and at the corresponding audio frames in synth.
pub(crate) struct Presentation {
    pub call: Fixture,
    layout: Layout,
    choose_ms: u64,
    slide_ms: [u64; 2],
    first: Option<(Thumb, Picture)>,
    second: Option<Picture>,
}

impl Presentation {
    pub fn start(layout: Layout, audio: Arc<MeetingAudio>, choose_ms: u64, slide_ms: [u64; 2], prepare: impl FnOnce(&Recorder, Arc<Vault>)) -> Self {
        assert!(4000 < choose_ms && choose_ms < slide_ms[0] && slide_ms[0] + 4000 < slide_ms[1]);
        let mut analysis = Answers::new();
        analysis.insert(1, Ok(Some(Analysis { shared: false, people: false, rect: None })));
        let window = || Message::Event(ScreenEvent::Window(layout));
        let f = prepared(true, false, vec![window()], Some(analysis), None, audio, prepare);
        wait_for("the initial watch", || !f.screen.commands.all().is_empty());
        let expected = match layout {
            Layout::Teams => "com.microsoft.teams2",
            Layout::Meet => "com.apple.Safari",
            Layout::Zoom => "us.zoom.xos",
            Layout::Other => "test.presentation",
        };
        assert!(matches!(&f.screen.commands.all()[0], Command::Watch { apps, browsers, pictures: true }
            if apps.iter().any(|id| id == expected) && browsers.is_empty() == (layout != Layout::Meet)));
        Self { call: f, layout, choose_ms, slide_ms, first: None, second: None }
    }

    pub fn advance(&mut self, at_ms: u64) {
        let f = &self.call;
        match at_ms {
            // Even a frame already queued when the person declines must never reach analysis.
            4000 => {
                *f.screens.replay_ms.lock().unwrap() = Some(at_ms);
                f.screen.asks.store(true, Ordering::SeqCst);
                f.screen.then(vec![Message::Event(ScreenEvent::Denied), Message::Frame(thumb(99, 3))]);
                assert!(f.screens.choose_window());
                wait_for("the refusal", || f.screens.status(&f.meeting) == Status::Denied && *f.warnings.lock().unwrap() == [NOT_CHOSEN]);
                assert!(analyzed(f).is_empty() && f.vault.read(&f.meeting).unwrap().pictures.is_empty());
            }
            // The person chooses the window on retry. The gallery is not a slide.
            _ if at_ms == self.choose_ms => {
                *f.screens.replay_ms.lock().unwrap() = Some(at_ms);
                f.screen.then(vec![Message::Event(ScreenEvent::Window(self.layout)), Message::Frame(thumb(1, 2)), glance(1)]);
                assert!(f.screens.choose_window());
                wait_for("the gallery", || f.vault.read(&f.meeting).unwrap().no_pictures.as_deref() == Some("nobody"));
            }
            _ if at_ms == self.slide_ms[0] => self.first = Some(present(f, at_ms, 2, "boards.png")),
            // A duplicate slide and a different frame with a face are both discarded.
            _ if at_ms == self.slide_ms[0] + 4000 => {
                *f.screens.replay_ms.lock().unwrap() = Some(at_ms);
                let mut messages = vec![Message::Frame(Thumb { frame: 3, ..self.first.as_ref().unwrap().0.clone() }), Message::Frame(thumb(4, 1))];
                messages.extend(answers(4, Some(vec![0.99])));
                f.screen.feed(messages);
                wait_for("the face check", || f.screen.commands.all().iter().any(|c| matches!(c, Command::Screen { frame: 4, .. })));
            }
            _ if at_ms == self.slide_ms[1] => self.second = Some(present(f, at_ms, 5, "meetings.png").1),
            _ => {}
        }
    }

    pub fn stop(&self) {
        let f = &self.call;
        assert_eq!(analyzed(f), [1, 2, 4, 5]);
        assert_eq!(keeps(f), [2, 5]);
        assert_eq!(f.events.lock().unwrap().len(), 2);

        let before = f.screen.forgotten.all().len();
        f.recorder.stop();
        wait_for("the shared window to be released", || f.screen.forgotten.all().len() > before);
    }

    /// Read back only after the writer has finished replacing the transcript.
    pub fn slides(self) -> Vec<Slide> {
        let f = self.call;
        let (_, first) = self.first.unwrap();
        let second = self.second.unwrap();
        let saved = f.vault.read(&f.meeting).unwrap();
        assert_eq!(saved.pictures.len(), 2);
        self.slide_ms.into_iter().zip([first, second])
            .enumerate()
            .map(|(i, (time, cut))| {
                let (info, bytes) = f.vault.picture(&f.meeting, i as u64 + 1).unwrap();
                assert_eq!(saved.pictures[i], info);
                assert_eq!((info.at_ms, info.mime.as_str()), (time, "image/webp"));
                let (width, height, pixels) = picture::decode(&bytes).unwrap();
                assert_eq!((width, height), (cut.width, cut.height));
                assert!(pixels == cut.rgba, "the vault should return exactly the shared area");
                let speaker = saved.segments.iter().find(|s| (s.start_ms..s.end_ms).contains(&info.at_ms)).and_then(|s| s.speaker.clone());
                Slide { info, bytes: bytes.to_vec(), speaker }
            })
            .collect()
    }
}

pub(crate) fn replay<T>(layout: Layout, script: impl FnOnce(&Arc<Vault>, &str, &Naming) -> T) -> (T, Vec<Slide>) {
    let audio = Arc::new(MeetingAudio::replay(&[], &vec![0.; 72 * 16000], crate::platform::Route::default(), 20, 1_000_000_000));
    let mut show = Presentation::start(layout, audio, 9000, [13_000, 25_000], |_, _| {});
    let result = script(&show.call.vault, &show.call.meeting, &show.call.naming);
    for time in [4000, 9000, 13_000, 17_000, 25_000] {
        show.advance(time);
    }
    show.stop();
    (result, show.slides())
}

#[test]
fn declining_then_sharing_keeps_only_the_two_distinct_safe_slides_at_their_original_times() {
    let (_, slides) = replay(Layout::Teams, |_, _, _| {});
    assert_eq!(slides.len(), 2);
    assert_ne!(slides[0].info.id, slides[1].info.id);
    assert!(slides[0].bytes != slides[1].bytes);
    assert!(slides.iter().all(|s| s.speaker.is_none()));
}
