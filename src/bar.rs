//! The status bar, the panel, and the message in place of a file that cannot
//! be shown.

use crate::text::Text;
use image::{Rgba, RgbaImage};

const MARGIN: f32 = 8.0;
/// The colour behind the message. `render` fills the window with it.
pub const BROKEN: [u8; 3] = [64, 13, 13];

/// Colours, and the size of text in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub bar: [u8; 3],
    pub text: [u8; 3],
    pub mark: [u8; 3],
    pub size: f32,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            background: [26; 3],
            foreground: [90, 165, 255],
            bar: [45; 3],
            text: [235; 3],
            mark: [200, 70, 20],
            size: 14.0,
        }
    }
}

/// The height of a line. At the usual size it is 24 pixels.
pub fn height(style: &Style, scale: f64) -> u32 {
    (f64::from(style.size) * 12.0 / 7.0 * scale).round() as u32
}

fn plain(w: u32, h: u32, [r, g, b]: [u8; 3]) -> RgbaImage {
    RgbaImage::from_pixel(w, h, Rgba([r, g, b, 255]))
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
        let style = text.style;
        let (scale, width) = (self.scale as f32, self.width as f32);
        let (size, margin) = (style.size * scale, MARGIN * scale);
        let mut image = plain(self.width, height(&style, self.scale), style.bar);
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
pub fn message(text: &mut Text, lines: &[String; 2], width: u32, scale: f64) -> RgbaImage {
    let style = text.style;
    let line = height(&style, scale);
    let mut image = plain(width, 2 * line, BROKEN);
    let (size, width) = (style.size * scale as f32, width as f32);
    for (i, words) in lines.iter().enumerate() {
        let words = text.shorten(&printable(words), size, width - 2.0 * MARGIN, i == 0);
        let x = (width - text.width(&words, size)) / 2.0;
        let y = (i as f32 + 0.7) * line as f32;
        text.draw(&mut image, &words, size, x.round(), y.round());
    }
    image
}

/// Labels and values in as many columns as fit. What does not is on other
/// pages, whose number is returned too.
pub fn panel(
    text: &mut Text,
    lines: &[[String; 2]],
    page: usize,
    room: [f64; 2],
    scale: f64,
) -> (RgbaImage, usize) {
    let (size, margin) = (text.style.size * scale as f32, MARGIN * scale as f32);
    let line = height(&text.style, scale);
    let widths = [0, 1].map(|i| {
        let widths = lines.iter().map(|l| text.width(&printable(&l[i]), size));
        widths.fold(0.0, f32::max) + 2.0 * margin
    });
    let column = (widths[0] + widths[1]).ceil().min(room[0] as f32);
    let rows = (room[1] as u32 / line).max(1) as usize;
    let all = rows * (room[0] as f32 / column) as usize;
    // The last place tells that there is more.
    let places = all - usize::from(all > 1 && all < lines.len());
    let pages = lines.len().div_ceil(places);
    // There may have been more before the window grew, or for another image.
    let page = page.min(pages - 1);
    let mut lines = lines[page * places..]
        .iter()
        .take(places)
        .cloned()
        .collect::<Vec<_>>();
    if places < all && pages > 1 {
        lines.resize(places, Default::default());
        lines.push([format!("{}/{pages}", page + 1), "Same key for more".into()]);
    }
    let width = column as u32 * lines.len().div_ceil(rows) as u32;
    let mut image = plain(width, line * lines.len().min(rows) as u32, text.style.bar);
    for (i, words) in lines.iter().enumerate() {
        let y = (i % rows) as f32 * line as f32 + line as f32 / 2.0 + size * 0.35;
        let mut x = (i / rows) as f32 * column + margin;
        let mut room = column - margin;
        for (words, width) in words.iter().zip(widths) {
            let words = text.shorten(&printable(words), size, room, false);
            text.draw(&mut image, &words, size, x.round(), y.round());
            x += width;
            room -= width;
        }
    }
    (image, pages)
}

/// A coloured square, with a white character in the middle.
pub fn badge(text: &mut Text, sign: &str, color: [u8; 3]) -> RgbaImage {
    let mut image = plain(64, 64, color);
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
        let mut text = Text::new(Style::default(), None, |_| {});
        let ground = Rgba([45, 45, 45, 255]);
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
            (0..48).any(|y| (x..width.min(x + 40)).any(|x| *image.get_pixel(x, y) != ground))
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
        let mut text = Text::new(Style::default(), None, |_| {});
        for width in [1, 300] {
            let image = message(
                &mut text,
                &["name\n", "reason"].map(String::from),
                width,
                1.5,
            );
            assert_eq!(image.dimensions(), (width, 72));
        }
    }

    #[test]
    fn a_panel_fits_its_room_and_shows_everything() {
        let mut text = Text::new(Style::default(), None, |_| {});
        let lines: Vec<_> = (0..60)
            .map(|i| [format!("C-{i}"), "Do it".into()])
            .collect();
        let mut draw = |lines: &[_], page, room: [f64; 2]| {
            let (image, pages) = panel(&mut text, lines, page, room, 1.0);
            let (w, h) = image.dimensions();
            assert!(f64::from(w) <= room[0] && f64::from(h) <= room[1].max(48.0));
            (w, h, pages)
        };
        let (w, h, pages) = draw(&lines, 0, [1000.0, 700.0]);
        assert!(w > 270 && h == 29 * 24 && pages == 1, "{w}x{h}");
        let (_, h, pages) = draw(&lines, 0, [150.0, 100.0]);
        assert_eq!((h, pages), (96, 20), "three lines, and one for the page");
        draw(&lines, 19, [150.0, 100.0]);
        assert_eq!(draw(&lines[..2], 0, [900.0, 700.0]).1, 48, "one column");
        for room in [[1.0, 1.0], [20.0, 900.0], [900.0, 20.0], [1000.0, 700.0]] {
            draw(&lines, 59, room);
        }
    }
}
