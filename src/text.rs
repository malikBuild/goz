//! Draws lines of text into images.

use crate::bar::Style;
use ab_glyph::{Font, FontArc, FontVec, GlyphId, PxScaleFont, ScaleFont, point};
use image::{Rgba, RgbaImage};
use std::{collections::HashSet, process::Command};

/// Latin, Greek and Cyrillic. Other scripts come from the system's fonts.
const FONT: &[u8] = include_bytes!("../assets/NotoSans-subset.ttf");

pub struct Text {
    pub style: Style,
    /// The usual font, then others for characters that it lacks.
    fonts: Vec<FontArc>,
    /// No font has these; the first font draws a box for them.
    hopeless: HashSet<char>,
    asked: Option<char>,
    /// Asks for a font with this character, to be passed to `found`.
    ask: Box<dyn Fn(char)>,
}

/// Asks fontconfig for a font with a character. Slow: not for the UI thread.
pub fn find_font(family: &str, c: char) -> Option<FontVec> {
    let output = Command::new("fc-match")
        .args(["-f", "%{index} %{file}"])
        .arg(format!("{family}:charset={:x}", u32::from(c)))
        .output()
        .ok()?;
    let output = String::from_utf8(output.stdout).ok()?;
    let (index, file) = output.split_once(' ')?;
    // The upper half of the index chooses a variation.
    let index = index.parse::<u32>().ok()? & 0xFFFF;
    let font = FontVec::try_from_vec_and_index(std::fs::read(file).ok()?, index).ok()?;
    glyph(&font, c).map(|_| font)
}

/// The glyph of a character, if it can be drawn. Colour emoji cannot.
fn glyph(font: &impl Font, c: char) -> Option<GlyphId> {
    let id = font.glyph_id(c);
    (id.0 != 0 && font.outline(id).is_some()).then_some(id)
}

impl Text {
    /// Prefers a font to the bundled one, if given.
    pub fn new(style: Style, font: Option<FontVec>, ask: impl Fn(char) + 'static) -> Self {
        let bundled = FontArc::try_from_slice(FONT).expect("the bundled font is valid");
        Text {
            style,
            fonts: font.map(Into::into).into_iter().chain([bundled]).collect(),
            hopeless: HashSet::new(),
            asked: None,
            ask: Box::new(ask),
        }
    }

    /// Takes the answer to `ask`.
    pub fn found(&mut self, font: Option<FontVec>) {
        let asked = self.asked.take();
        match font {
            Some(font) => self.fonts.push(font.into()),
            None => self.hopeless.extend(asked),
        }
    }

    /// The font and the glyph to draw a character with.
    fn font(&mut self, c: char, size: f32) -> (PxScaleFont<FontArc>, GlyphId) {
        // Sizes are given per em, but the library counts from top to bottom.
        let scaled = |font: &FontArc| {
            let em = font.units_per_em().unwrap_or(1000.0);
            font.clone().into_scaled(size * font.height_unscaled() / em)
        };
        let box_or_glyph = self.fonts[0].glyph_id(c);
        if box_or_glyph.0 == 0 && !self.hopeless.contains(&c) {
            if let Some(found) = self.fonts[1..]
                .iter()
                .find_map(|f| Some((scaled(f), glyph(f, c)?)))
            {
                return found;
            }
            if self.asked.is_none() {
                self.asked = Some(c);
                (self.ask)(c);
            }
        }
        (scaled(&self.fonts[0]), box_or_glyph)
    }

    fn advance(&mut self, c: char, size: f32) -> f32 {
        let (font, id) = self.font(c, size);
        font.h_advance(id)
    }

    pub fn width(&mut self, text: &str, size: f32) -> f32 {
        text.chars().map(|c| self.advance(c, size)).sum()
    }

    /// Shortens text to a width, marking the cut. Keeps the start or the end.
    pub fn shorten(&mut self, text: &str, size: f32, width: f32, keep_end: bool) -> String {
        if self.width(text, size) <= width {
            return text.into();
        }
        let mut left = width - self.advance('…', size);
        let mut fits = |c: &char| {
            left -= self.advance(*c, size);
            left >= 0.0
        };
        if keep_end {
            let end: Vec<_> = text.chars().rev().take_while(&mut fits).collect();
            std::iter::once('…').chain(end.into_iter().rev()).collect()
        } else {
            text.chars().take_while(&mut fits).chain(['…']).collect()
        }
    }

    /// Draws text whose baseline starts at `x`, `y`. What does not fit is cut.
    pub fn draw(&mut self, to: &mut RgbaImage, text: &str, size: f32, x: f32, y: f32) {
        let mut x = x;
        for c in text.chars() {
            let (font, id) = self.font(c, size);
            let glyph = id.with_scale_and_position(font.scale(), point(x, y));
            if let Some(outline) = font.outline_glyph(glyph) {
                let corner = outline.px_bounds().min;
                outline.draw(|dx, dy, cover| {
                    let (px, py) = (corner.x + dx as f32, corner.y + dy as f32);
                    // Casting stops at zero, so check the sign first.
                    if px >= 0.0
                        && py >= 0.0
                        && let Some(Rgba(pixel)) = to.get_pixel_mut_checked(px as u32, py as u32)
                    {
                        for (v, to) in pixel.iter_mut().zip(self.style.text) {
                            let way = f32::from(to) - f32::from(*v);
                            *v = (f32::from(*v) + way * cover.clamp(0.0, 1.0)) as u8;
                        }
                    }
                });
            }
            x += font.h_advance(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    fn ink(text: &mut Text, line: &str) -> u64 {
        let mut image = RgbaImage::new(200, 40);
        text.draw(&mut image, line, 20.0, 5.0, 28.0);
        image.pixels().map(|p| u64::from(p.0[0])).sum()
    }

    #[test]
    fn the_bundled_font_has_turkish_and_punctuation() {
        let mut text = Text::new(Style::default(), None, |c| panic!("missing {c}"));
        for c in "çğıİöşüÇĞIÖŞÜâîûéßñΩЖ…–“”€\u{327}\u{FFFD}".chars() {
            assert!(ink(&mut text, &c.to_string()) > 0, "{c}");
        }
        let mut with = |a, b| assert_ne!(ink(&mut text, a), ink(&mut text, b));
        with("ı", "i");
        with("İ", "I");
    }

    #[test]
    fn asks_once_for_other_scripts_and_then_draws_a_box() {
        let asked = Rc::new(RefCell::new(String::new()));
        let log = asked.clone();
        let mut text = Text::new(Style::default(), None, move |c| log.borrow_mut().push(c));
        let boxes = ink(&mut text, "日本日");
        assert!(boxes > 0);
        text.found(None);
        assert_eq!(ink(&mut text, "日本日"), boxes);
        assert_eq!(*asked.borrow(), "日本");
        text.found(None);
        ink(&mut text, "日本日");
        assert_eq!(*asked.borrow(), "日本");
    }

    #[test]
    fn shortens_at_either_end() {
        let mut text = Text::new(Style::default(), None, |_| {});
        let name = "folder/a long name.png";
        assert_eq!(text.shorten(name, 14.0, 999.0, true), name);
        let end = text.shorten(name, 14.0, 80.0, true);
        assert!(end.starts_with('…') && end.ends_with("me.png"), "{end}");
        let start = text.shorten(name, 14.0, 80.0, false);
        assert!(start.starts_with("folder/") && start.ends_with('…'));
        assert!(text.width(&start, 14.0) <= 80.0 && text.width(&end, 14.0) <= 80.0);
        assert_eq!(text.shorten(name, 14.0, 0.0, true), "…");
    }

    #[test]
    fn drawing_outside_is_harmless() {
        let mut text = Text::new(Style::default(), None, |_| {});
        let mut image = RgbaImage::new(5, 5);
        text.draw(&mut image, "Wide text", 40.0, -20.0, 3.0);
        text.draw(&mut image, "Wide text", 40.0, 2.0, -9.0);
    }
}
