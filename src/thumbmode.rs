//! What the window shows and does in thumbnail mode.

use crate::{
    app::{App, Status},
    bar::BROKEN,
    loader::Outcome,
    render::{BACKGROUND, Shape},
    thumbs::SIDES,
};
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, Instant},
};

/// Two clicks on a file within this time open it.
const DOUBLE_CLICK: Duration = Duration::from_millis(300);

/// The frame of the selected file and the gap inside it, a file that is not
/// loaded yet, a marked one, and one that cannot be shown.
pub const SIGNS: [(&str, [u8; 3]); 5] = [
    ("", [90, 165, 255]),
    ("", BACKGROUND),
    ("", [45; 3]),
    ("*", [200, 70, 20]),
    ("×", BROKEN),
];

impl App {
    /// Goes from the image to the thumbnails, or opens the selected file.
    pub fn switch(&mut self) {
        self.in_grid ^= true;
        self.press = None;
        self.marking = None;
        self.slideshow.loading();
        self.status = Status::Loading;
        self.moved = true;
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.thumbs.clear();
        }
        if self.in_grid {
            // The next key may arrive with this one.
            self.arrange();
        }
    }

    fn select(&mut self, index: usize) {
        self.list.go(index);
        self.moved = true;
    }

    /// Lays out the grid after any change, and asks for what is missing.
    pub fn arrange(&mut self) {
        let (area, at, len) = (self.area(), self.list.number() - 1, self.list.len());
        let Some(gfx) = &mut self.gfx else { return };
        let scale = gfx.window.scale_factor();
        self.grid.arrange(area, scale, at, len);

        let path = |i| Some(self.list.get(i)?.0.to_path_buf());
        let visible: HashSet<_> = self.grid.visible().filter_map(path).collect();
        let needed = self.grid.visible().map(|i| (i, self.grid.needed()));
        let nearby = self.grid.nearby().map(|i| (i, SIDES[0]));
        let wanted = needed.chain(nearby);
        let wanted = wanted.filter_map(|(i, side)| Some((path(i)?, side)));
        self.loader.want(None, false, wanted.collect());

        let thumbs = &mut gfx.renderer.thumbs;
        thumbs.retain(|path, _| visible.contains(path));
        let new = visible.iter().filter(|path| !thumbs.contains_key(*path));
        let new: Vec<_> = new.collect();
        new.into_iter().for_each(|path| self.show_thumb(path));
        self.refresh();
    }

    /// The largest thumbnail of a file in memory.
    pub fn thumb(&self, path: &Path) -> Option<Outcome> {
        let mut sides = SIDES.iter().rev();
        sides.find_map(|side| self.loader.get(path, *side))
    }

    /// Puts a thumbnail in the grid, in place of an old or smaller one.
    pub fn show_thumb(&mut self, path: &Path) {
        let outcome = self.thumb(path);
        if let (Some(gfx), Some(outcome)) = (&mut self.gfx, outcome) {
            let thumb = outcome.and_then(|picture| {
                let texture = gfx.renderer.small(&picture.frame.image)?;
                Ok((texture, picture.size))
            });
            gfx.renderer.thumbs.insert(path.into(), thumb.ok());
            gfx.window.request_redraw();
        }
    }

    /// The grid as drawn.
    pub fn cells(&self) -> Vec<Shape<'_>> {
        let mut shapes = Vec::new();
        let Some(gfx) = self.gfx.as_ref().filter(|_| self.in_grid) else {
            return shapes;
        };
        let [frame, gap, loading, mark, broken] = &gfx.renderer.signs[..] else {
            return shapes;
        };
        let line = (3.0 * gfx.window.scale_factor()).round();
        let side = self.grid.side;
        for i in self.grid.visible() {
            let Some((path, marked)) = self.list.get(i) else {
                break;
            };
            let (texture, size) = match gfx.renderer.thumbs.get(path) {
                Some(Some((texture, size))) => (texture, (*size).into()),
                Some(None) => (broken, [u32::MAX; 2]),
                None => (loading, [u32::MAX; 2]),
            };
            // Small images are not enlarged.
            let size = size.map(f64::from);
            let zoom = (side / size[0].max(size[1])).min(1.0);
            let [w, h] = size.map(|v| (v * zoom).round().max(1.0));
            let [x, y] = self.grid.middle(i);
            let [x, y] = [x - w / 2.0, y - h / 2.0].map(f64::round);
            let around = |by: f64| [x - by, y - by, w + 2.0 * by, h + 2.0 * by];
            if i + 1 == self.list.number() {
                shapes.extend([(around(2.0 * line), frame), (around(line), gap)]);
            }
            shapes.push((around(0.0), texture));
            if marked {
                let [x, y] = [x + w - 5.0 * line, y + h - 5.0 * line];
                shapes.push(([x, y, 7.0 * line, 7.0 * line], mark));
            }
        }
        shapes
    }

    /// Handles the keys of this mode. Returns false for other keys.
    pub fn grid_key(&mut self, key: &str, count: Option<u32>) -> bool {
        let steps = count.unwrap_or(1) as isize;
        let page = steps.saturating_mul(self.grid.rows as isize);
        let at = self.list.number() - 1;
        let to = match (self.ctrl, key) {
            (true, "j") => self.grid.scroll(page, at),
            (true, "k") => self.grid.scroll(-page, at),
            (false, "h") => at.saturating_add_signed(-steps),
            (false, "j") => self.grid.step_rows(steps, at),
            (false, "k") => self.grid.step_rows(-steps, at),
            (false, "l") => at.saturating_add_signed(steps),
            (false, "+" | "-") => {
                self.grid.level += if key == "+" { steps } else { -steps };
                at
            }
            (false, "R") => {
                self.oldest = self.loader.forget(|_| true);
                at
            }
            // These are for the image.
            (true, "6") | (false, "n" | "p" | "[" | "]" | "a" | "A" | "s") => return true,
            _ => return false,
        };
        self.select(to);
        true
    }

    pub fn grid_click(&mut self) {
        let Some(index) = self.grid.at(self.pointer) else {
            return;
        };
        let now = Instant::now();
        let last = self.clicked.replace((index, now));
        self.select(index);
        if last.is_some_and(|(i, time)| i == index && now - time < DOUBLE_CLICK) {
            self.switch();
        }
    }

    /// Marks or unmarks the file under the pointer. While the button is held,
    /// others get the same state.
    pub fn grid_mark(&mut self) {
        let index = self.grid.at(self.pointer);
        if let Some((index, (_, marked))) = index.and_then(|i| Some((i, self.list.get(i)?))) {
            let marked = *self.marking.get_or_insert(!marked);
            self.list.mark(index, marked);
            self.refresh();
        }
    }

    pub fn grid_wheel(&mut self, steps: f64) {
        // Touchpads send small parts of a step.
        self.wheel -= steps;
        let rows = self.wheel.trunc();
        self.wheel -= rows;
        let rows = rows as isize
            * if self.ctrl {
                self.grid.rows as isize
            } else {
                1
            };
        let to = self.grid.scroll(rows, self.list.number() - 1);
        self.select(to);
    }
}
