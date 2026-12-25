//! The status bar, and the message in place of a file that cannot be shown.

use crate::text::Text;
use image::{Rgba, RgbaImage};

const SIZE: f32 = 14.0;
const HEIGHT: f64 = 24.0;
const MARGIN: f32 = 8.0;
const BAR: Rgba<u8> = Rgba([45, 45, 45, 255]);
/// The colour behind the message. `render` fills the window with it.
pub const BROKEN: [u8; 3] = [64, 13, 13];

pub fn height(scale: f64) -> u32 {
    (HEIGHT * scale).round() as u32
}

/// What the bar says. Equal bars look the same.
#[derive(Clone, Default, PartialEq)]
pub struct Bar {
    pub left: String,
    /// The left text is a notice, which matters most at its start.
    pub notice: bool,
    pub right: String,
    pub width: u32,
    pub scale: f64,
}

impl Bar {
    pub fn draw(&self, text: &mut Text) -> RgbaImage {
        let (scale, width) = (self.scale as f32, self.width as f32);
        let (size, margin) = (SIZE * scale, MARGIN * scale);
        let mut image = RgbaImage::from_pixel(self.width, height(self.scale), BAR);
        let baseline = (image.height() as f32 + size * 0.7) / 2.0;
        // The left text gives way first.
        let right = text.shorten(&self.right, size, width - 2.0 * margin, true);
        let right_at = width - margin - text.width(&right, size);
        text.draw(&mut image, &right, size, right_at.round(), baseline.round());
        let room = right_at - 3.0 * margin;
        if room > 3.0 * size {
            let left = printable(&self.left);
            let left = text.shorten(&left, size, room, !self.notice);
            text.draw(&mut image, &left, size, margin, baseline.round());
        }
        image
    }
}

/// Lines centred in an image of a given width.
pub fn message(text: &mut Text, lines: [&str; 2], width: u32, scale: f64) -> RgbaImage {
    let [r, g, b] = BROKEN;
    let line = height(scale);
    let mut image = RgbaImage::from_pixel(width, 2 * line, Rgba([r, g, b, 255]));
    let (size, width) = (SIZE * scale as f32, width as f32);
    for (i, words) in lines.into_iter().enumerate() {
        let words = text.shorten(&printable(words), size, width - 2.0 * MARGIN, i == 0);
        let x = (width - text.width(&words, size)) / 2.0;
        let y = (i as f32 + 0.7) * line as f32;
        text.draw(&mut image, &words, size, x.round(), y.round());
    }
    image
}

/// A coloured square, with a white character in the middle.
pub fn badge(text: &mut Text, sign: &str, [r, g, b]: [u8; 3]) -> RgbaImage {
    let mut image = RgbaImage::from_pixel(64, 64, Rgba([r, g, b, 255]));
    let x = (64.0 - text.width(sign, 64.0)) / 2.0;
    // The asterisk sits higher than other signs.
    let y = if sign == "*" { 67.0 } else { 54.0 };
    text.draw(&mut image, sign, 64.0, x, y);
    image
}

/// File names may hold line breaks and other control characters.
fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{FFFD}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_left_text_gives_way_first() {
        let mut text = Text::new(|_| {});
        let mut column = |left: &str, width, x: u32| {
            let (left, right) = (left.into(), "100%  1/2".into());
            let bar = Bar {
                left,
                right,
                width,
                scale: 2.0,
                notice: false,
            };
            let image = bar.draw(&mut text);
            assert_eq!(image.dimensions(), (width, 48));
            (0..48).any(|y| (x..width.min(x + 40)).any(|x| *image.get_pixel(x, y) != BAR))
        };
        let long = "a\nvery long name ".repeat(20);
        assert!(column(&long, 800, 16) && column(&long, 800, 700));
        assert!(column("", 800, 700) && !column("", 800, 16));
        for width in [1, 20, 60, 200] {
            column(&long, width, 0);
        }
    }

    #[test]
    fn message_fits_any_width() {
        let mut text = Text::new(|_| {});
        for width in [1, 300] {
            let image = message(&mut text, ["name\n", "reason"], width, 1.5);
            assert_eq!(image.dimensions(), (width, 72));
        }
    }
}
