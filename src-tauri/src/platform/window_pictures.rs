//! The pictures of a call window in the memory of this app, for the systems where the app itself takes them: the newest
//! one, and the one that the caller asked about. Each command of a frame (`meeting_screen::Command`) is answered here, and
//! no picture reaches the engine or the vault without the face detector (`face_gate`).

mod mark;

use super::{
    face_gate::{self, FaceGate},
    meeting_screen::{Event, Layout, Look, Message, Picture, Rect, ScreenModels, Text, Thumb},
};
use image::{imageops, Rgba, RgbaImage};
use meetings_wire::Face;
use std::sync::{mpsc::SyncSender, Arc};

/// The width of the small picture of each frame.
const THUMB: u32 = 384;
/// The largest side of a picture for the engine, on which a face that was missed is too small to know.
const GLANCE: u32 = 512;
/// The widest picture for the face detector.
const SCANNED: u32 = 1280;
const MAX_KEPT: u64 = 4096 * 2304;
/// The widest picture in which the mark of the speaker is looked for.
const MARKED: u32 = 1920;
/// The name is in the lower part of a tile (`screens::reading`).
const LABEL_FROM: f32 = 0.55;
/// A face with this score is covered: the detector is not sure of it, and a cover too many costs nothing.
const COVERED: f32 = 0.3;

type Frame = Arc<RgbaImage>;

pub struct Pictures {
    gate: FaceGate,
    out: SyncSender<Message>,
    number: u64,
    newest: Option<(u64, Frame)>,
    /// The frame that the caller asked about. It stays while the engine thinks and newer ones come.
    asked: Option<(u64, Frame)>,
}

/// Each answer goes to the caller through `out`, and `false` says that the caller is gone.
impl Pictures {
    pub fn new(models: Option<ScreenModels>, out: SyncSender<Message>) -> Self {
        Self { gate: FaceGate::new(models, out.clone()), out, number: 0, newest: None, asked: None }
    }

    pub fn forget(&mut self) {
        (self.newest, self.asked) = (None, None);
    }

    pub fn newest(&self) -> Option<&RgbaImage> {
        self.newest.as_ref().map(|(_, image)| &**image)
    }

    /// Takes the next picture of the window. With `tell` the caller gets its small one.
    pub fn add(&mut self, image: RgbaImage, tell: bool) {
        self.number += 1;
        if tell {
            let small = imageops::thumbnail(&image, THUMB, (image.height() * THUMB / image.width()).clamp(1, GLANCE));
            // The caller takes the next one when it is busy.
            let _ = self.out.try_send(Message::Frame(Thumb { frame: self.number, width: small.width(), height: small.height(), rgba: small.into_raw() }));
        }
        self.newest = Some((self.number, Arc::new(image)));
    }

    fn held(&self, frame: u64) -> Option<Frame> {
        [&self.asked, &self.newest].into_iter().flatten().find(|(number, _)| *number == frame).map(|(_, held)| held.clone())
    }

    fn say(&self, message: Message) -> bool {
        self.out.send(message).is_ok()
    }

    /// `Command::Analyze`.
    pub fn analyze(&mut self, frame: u64) -> bool {
        self.asked = self.held(frame).map(|held| (frame, held));
        let Some((_, held)) = &self.asked else { return self.say(Message::Event(Event::Dropped(frame))) };
        let shown = picture(frame, &smaller(held, SCANNED, SCANNED, meetings_wire::MAX_IMAGE_PIXELS as u64));
        self.gate.look(shown, |picture, faces| match faces.and_then(|faces| cover(&picture, &faces)) {
            Some(covered) => Message::Glance(covered),
            None => Message::Event(Event::Dropped(picture.frame)),
        })
    }

    /// `Command::Screen`.
    pub fn screen(&self, frame: u64, rect: Rect) -> bool {
        match self.held(frame).and_then(|held| cut(&held, rect)) {
            Some(part) => self.gate.look(picture(frame, &smaller(&part, SCANNED, u32::MAX, meetings_wire::MAX_IMAGE_PIXELS as u64)), face_gate::scores),
            None => self.say(Message::Event(Event::Faces { frame, scores: None })),
        }
    }

    /// `Command::Keep`.
    pub fn keep(&mut self, frame: u64, rect: Rect) -> bool {
        let part = self.held(frame).and_then(|held| cut(&held, rect));
        self.asked = None;
        self.say(match part {
            Some(part) => Message::Picture(picture(frame, &smaller(&part, u32::MAX, u32::MAX, MAX_KEPT))),
            None => Message::Event(Event::Dropped(frame)),
        })
    }
}

/// The tile that the program marks, and what `read` finds on it, where its name is.
pub fn speaker(window: &RgbaImage, layout: Layout, read: impl FnOnce(&RgbaImage, Rect) -> Option<Vec<Text>>) -> Look {
    let small = smaller(window, MARKED, u32::MAX, u64::MAX);
    let highlight = mark::marked_tile(small.as_raw(), small.width() as usize, small.height() as usize, layout);
    let label = highlight.map(|tile| Rect::new(tile.x, tile.y + tile.h * LABEL_FROM, tile.w, tile.h * (1.0 - LABEL_FROM)));
    let texts = label.and_then(|label| read(window, label)).unwrap_or_default();
    Look { frame: 0, layout, width: window.width(), height: window.height(), faces: Vec::new(), tiles: Vec::new(), texts, highlight }
}

/// A picture of the desktop, blue first and with a byte that says nothing, as red, green, blue and alpha.
pub fn rgba(width: u32, height: u32, stride: usize, pixels: &[u8]) -> Option<RgbaImage> {
    let row = width as usize * 4;
    let bytes = pixels.chunks(stride).take(height as usize).flat_map(|line| line[..row].chunks_exact(4)).flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255]).collect();
    RgbaImage::from_raw(width, height, bytes).filter(|image| image.width() > 0 && image.height() > 0)
}

/// The image inside these limits, smaller when it has to be.
fn smaller(image: &RgbaImage, wide: u32, high: u32, pixels: u64) -> RgbaImage {
    let (width, height) = (f64::from(image.width()), f64::from(image.height()));
    let scale = (f64::from(wide) / width).min(f64::from(high) / height).min((pixels as f64 / (width * height)).sqrt());
    if scale >= 1.0 {
        return image.clone();
    }
    let side = |length: f64| ((length * scale) as u32).max(1);
    imageops::resize(image, side(width), side(height), imageops::FilterType::Triangle)
}

/// A part of a window, or none when it is too small to be a picture.
fn cut(window: &RgbaImage, part: Rect) -> Option<RgbaImage> {
    let (width, height) = (window.width() as f32, window.height() as f32);
    let (x, y, w, h) = ((part.x * width).round() as u32, (part.y * height).round() as u32, (part.w * width).round() as u32, (part.h * height).round() as u32);
    let part = imageops::crop_imm(window, x, y, w, h).to_image();
    (part.width() >= 8 && part.height() >= 8).then_some(part)
}

fn picture(frame: u64, image: &RgbaImage) -> Picture {
    Picture { frame, width: image.width(), height: image.height(), rgba: image.as_raw().clone() }
}

/// The picture for the engine: every person is grey, from over the head to the chest, and it is small.
fn cover(picture: &Picture, faces: &[Face]) -> Option<Picture> {
    let mut image = RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())?;
    let (width, height) = (image.width() as f32, image.height() as f32);
    for [x, y, w, h] in faces.iter().filter(|face| face.score >= COVERED).map(|face| face.place) {
        let side = |at: f32, length: f32| (at * length).clamp(0.0, length) as u32;
        for row in side(y - h / 2.0, height)..side(y + h * 4.0, height) {
            for column in side(x - w, width)..side(x + w * 2.0, width) {
                image.put_pixel(column, row, Rgba([128, 128, 128, 255]));
            }
        }
    }
    Some(self::picture(picture.frame, &smaller(&image, GLANCE, GLANCE, u64::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]))
    }

    #[test]
    fn a_picture_of_the_desktop_becomes_red_first_without_the_end_of_its_rows() {
        let image = rgba(1, 2, 8, &[3, 2, 1, 0, 9, 9, 9, 9, 6, 5, 4, 0, 9, 9, 9, 9]).unwrap();
        assert_eq!(image.as_raw(), &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(rgba(0, 0, 4, &[]).is_none());
    }

    #[test]
    fn a_person_is_covered_down_to_the_chest_and_the_picture_is_small() {
        let face = |score: f32| Face { score, place: [0.4, 0.2, 0.1, 0.1] };
        let covered = cover(&picture(4, &window(1024, 512)), &[face(0.5)]).unwrap();
        assert_eq!((covered.frame, covered.width, covered.height), (4, 512, 256));
        let at = |x: usize, y: usize| covered.rgba[(y * 512 + x) * 4];
        for (x, y) in [(230, 60), (170, 50), (300, 150)] {
            assert_eq!(at(x, y), 128, "({x}, {y})");
        }
        for (x, y) in [(100, 60), (230, 20), (230, 200)] {
            assert_eq!(at(x, y), 10, "({x}, {y})");
        }
        let doubtful = cover(&picture(4, &window(64, 64)), &[face(0.1)]).unwrap();
        assert!(doubtful.rgba.chunks_exact(4).all(|pixel| pixel[0] == 10));
    }

    #[test]
    fn a_part_is_cut_by_fractions_and_a_sliver_is_none() {
        let part = cut(&window(100, 50), Rect::new(0.5, 0.5, 0.5, 0.5)).unwrap();
        assert_eq!(part.dimensions(), (50, 25));
        assert!(cut(&window(100, 50), Rect::new(0.0, 0.0, 0.05, 1.0)).is_none());
        assert_eq!(smaller(&window(3000, 1000), 1280, u32::MAX, u64::MAX).dimensions(), (1280, 426));
        assert_eq!(smaller(&window(100, 50), 1280, 1280, 5000).dimensions(), (100, 50));
    }
}
