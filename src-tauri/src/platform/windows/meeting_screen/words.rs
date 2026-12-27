//! Reading text in a part of a window with the reader of Windows (`Windows.Media.Ocr`), which runs on the device and comes
//! with the languages of the person.

use crate::platform::meeting_screen::{Rect, Text};
use image::{imageops, RgbaImage};
use windows::{
    core::Result,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
};

/// How much larger the letters become: the name on a tile is smaller than what the reader finds.
const LARGER: u32 = 3;

/// The lines of text in `part` of a window, with their places in the window. None when there is nothing to read with.
pub fn read(window: &RgbaImage, part: Rect) -> Option<Vec<Text>> {
    let (width, height) = (window.width() as f32, window.height() as f32);
    let (x, y) = ((part.x * width) as u32, (part.y * height) as u32);
    let cut = imageops::crop_imm(window, x, y, (part.w * width) as u32, (part.h * height) as u32).to_image();
    if cut.width() == 0 || cut.height() == 0 {
        return Some(Vec::new());
    }
    let longest = OcrEngine::MaxImageDimension().ok()?;
    let larger = LARGER.min(longest / cut.width().max(cut.height()));
    if larger == 0 {
        return None;
    }
    let gray = imageops::resize(&imageops::grayscale(&cut), cut.width() * larger, cut.height() * larger, imageops::FilterType::CatmullRom);
    let lines = lines(gray.as_raw(), gray.width(), gray.height()).ok()?;
    let larger = larger as f32;
    let place = |[left, top, right, bottom]: [f32; 4]| Rect::new((x as f32 + left / larger) / width, (y as f32 + top / larger) / height, (right - left) / larger / width, (bottom - top) / larger / height);
    Some(lines.into_iter().map(|(text, sides)| Text { text, rect: place(sides) }).collect())
}

/// The lines in a grey picture, each with its left, top, right and bottom.
fn lines(gray: &[u8], width: u32, height: u32) -> Result<Vec<(String, [f32; 4])>> {
    let bytes = DataWriter::new()?;
    bytes.WriteBytes(gray)?;
    let picture = SoftwareBitmap::CreateCopyFromBuffer(&bytes.DetachBuffer()?, BitmapPixelFormat::Gray8, width as i32, height as i32)?;
    let read = OcrEngine::TryCreateFromUserProfileLanguages()?.RecognizeAsync(&picture)?.join()?;
    let mut found = Vec::new();
    for line in read.Lines()? {
        let mut sides = [f32::MAX, f32::MAX, 0.0, 0.0];
        for word in line.Words()? {
            let word = word.BoundingRect()?;
            sides = [sides[0].min(word.X), sides[1].min(word.Y), sides[2].max(word.X + word.Width), sides[3].max(word.Y + word.Height)];
        }
        found.push((line.Text()?.to_string(), sides));
    }
    Ok(found)
}
