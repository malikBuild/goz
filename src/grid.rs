//! Places thumbnails in rows, and moves the selection among them.

use crate::thumbs::SIDES;
use std::ops::Range;

/// The sides of a cell, in logical pixels.
const CELLS: [f64; 9] = [48.0, 64.0, 96.0, 128.0, 160.0, 256.0, 384.0, 512.0, 1024.0];
/// The most files to load in advance on each side. The smallest cells would
/// otherwise take hundreds of MB.
const NEARBY: usize = 100;
/// The room around a cell.
const MARGIN: f64 = 8.0;

#[derive(Default)]
pub struct Grid {
    /// Steps from the middle one of the `CELLS`.
    pub level: isize,
    /// The side of a cell, in physical pixels.
    pub side: f64,
    /// From one cell to the next.
    pitch: f64,
    columns: usize,
    pub rows: usize,
    /// The number of files, and the first one on screen.
    len: usize,
    first: usize,
    corner: [f64; 2],
}

/// The level whose cells have at least this side, in logical pixels.
pub fn level(side: f64) -> Option<isize> {
    let larger = CELLS.iter().position(|&cell| cell >= side)?;
    (side > 0.0).then_some(larger as isize - 4)
}

impl Grid {
    /// Fits whole rows into an area, among them the file `at`. Comes before
    /// anything else.
    pub fn arrange(&mut self, area: [f64; 2], scale: f64, at: usize, len: usize) {
        self.level = self.level.clamp(-4, 4);
        let cell = CELLS[(self.level + 4) as usize] * scale;
        let margins = 2.0 * (MARGIN * scale).round();
        let room = area[0].min(area[1]) - margins;
        self.side = cell.min(f64::from(SIDES[2])).min(room).floor().max(1.0);
        self.pitch = self.side + margins;
        let cells = area.map(|a| (a / self.pitch).max(1.0).floor());
        let left = [0, 1].map(|i| area[i] - cells[i] * self.pitch);
        self.corner = left.map(|left| (left.max(0.0) / 2.0).floor());
        [self.columns, self.rows] = cells.map(|n| n as usize);
        self.len = len;
        let row = at / self.columns;
        let top = (self.first / self.columns).clamp((row + 1).saturating_sub(self.rows), row);
        self.first = top.min(self.last_top()) * self.columns;
    }

    /// The smallest kind of thumbnail that fills a cell.
    pub fn needed(&self) -> u32 {
        let fills = |side: &u32| f64::from(*side) >= self.side;
        SIDES.into_iter().find(fills).unwrap_or(SIDES[2])
    }

    fn last_top(&self) -> usize {
        self.len.div_ceil(self.columns).saturating_sub(self.rows)
    }

    /// Scrolls by rows, and returns the new selection: the nearest one on
    /// screen to `at` in the same column.
    pub fn scroll(&mut self, by: isize, at: usize) -> usize {
        let top = self.first / self.columns;
        let top = top.saturating_add_signed(by).min(self.last_top());
        self.first = top * self.columns;
        let row = (at / self.columns).clamp(top, top + self.rows - 1);
        self.cell(row, at % self.columns)
    }

    /// The file some rows below or above, or in the last or first row.
    pub fn step_rows(&self, by: isize, at: usize) -> usize {
        let last = self.len.saturating_sub(1) / self.columns;
        let row = (at / self.columns).saturating_add_signed(by).min(last);
        self.cell(row, at % self.columns)
    }

    fn cell(&self, row: usize, column: usize) -> usize {
        (row * self.columns + column).min(self.len.saturating_sub(1))
    }

    pub fn visible(&self) -> Range<usize> {
        self.first..(self.first + self.rows * self.columns).min(self.len)
    }

    /// The files up to one screen below, then those above.
    pub fn nearby(&self) -> impl Iterator<Item = usize> + use<> {
        let Range { start, end } = self.visible();
        let page = (self.rows * self.columns).min(NEARBY);
        (end..(end + page).min(self.len)).chain(start.saturating_sub(page)..start)
    }

    /// The middle of a file's cell.
    pub fn middle(&self, index: usize) -> [f64; 2] {
        let index = index.saturating_sub(self.first);
        let cell = [index % self.columns, index / self.columns];
        [0, 1].map(|i| self.corner[i] + (cell[i] as f64 + 0.5) * self.pitch)
    }

    pub fn at(&self, point: [f64; 2]) -> Option<usize> {
        let [x, y] = [0, 1].map(|i| ((point[i] - self.corner[i]) / self.pitch).floor());
        let inside = x >= 0.0 && y >= 0.0 && x < self.columns as f64;
        let index = self.first + y as usize * self.columns + x as usize;
        (inside && self.visible().contains(&index)).then_some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five columns and three rows of 160 pixel cells.
    fn grid(at: usize, len: usize) -> Grid {
        let mut grid = Grid::default();
        grid.arrange([900.0, 600.0], 1.0, at, len);
        assert_eq!((grid.columns, grid.rows, grid.side), (5, 3, 160.0));
        grid
    }

    #[test]
    fn steps_between_rows_keep_the_column() {
        let g = grid(0, 23);
        for (by, from, to) in [
            (1, 2, 7),
            (2, 2, 12),
            (9, 2, 22),
            (9, 4, 22),
            (1, 22, 22),
            (-1, 22, 17),
            (-9, 22, 2),
            (isize::MAX, 0, 20),
            (isize::MIN, 9, 4),
        ] {
            assert_eq!(g.step_rows(by, from), to, "{from} by {by}");
        }
    }

    #[test]
    fn the_selection_stays_on_screen() {
        let mut g = grid(0, 100);
        assert_eq!((g.visible(), g.nearby().count()), (0..15, 15));
        for (at, first) in [(14, 0), (15, 5), (99, 85), (86, 85), (84, 80), (0, 0)] {
            g.arrange([900.0, 600.0], 1.0, at, 100);
            assert_eq!(g.visible(), first..first + 15, "{at}");
        }
        assert_eq!(g.scroll(1, 2), 7);
        assert_eq!(g.scroll(1, 7), 12);
        assert_eq!(g.scroll(1, 17), 17);
        assert_eq!(g.nearby().collect::<Vec<_>>()[14..17], [44, 0, 1]);
        assert_eq!(g.scroll(3, 17), 32);
        assert_eq!(g.scroll(isize::MAX, 32), 87);
        assert_eq!(g.visible(), 85..100);
        assert_eq!(g.scroll(isize::MIN, 87), 12);
        // Removing files, or a wider window, leaves no empty rows behind.
        g.arrange([900.0, 600.0], 1.0, 50, 51);
        assert_eq!(g.visible(), 40..51);
        g.arrange([1800.0, 600.0], 1.0, 50, 51);
        assert_eq!((g.columns, g.visible()), (10, 30..51));
    }

    #[test]
    fn points_and_cells_agree() {
        let mut g = grid(0, 23);
        g.scroll(1, 0);
        for i in g.visible() {
            assert_eq!(g.at(g.middle(i)), Some(i));
        }
        assert_eq!(g.visible(), 5..20);
        g.scroll(9, 0);
        assert_eq!(g.at(g.middle(22)), Some(22));
        assert_eq!(g.at(g.middle(23)), None, "past the last file");
        assert_eq!((g.at([1.0, 99.0]), g.at([99.0, 599.0])), (None, None));
    }

    #[test]
    fn finds_the_next_larger_cell() {
        for (side, expected) in [(1.0, -4), (100.0, -1), (160.0, 0), (1024.0, 4)] {
            assert_eq!(level(side), Some(expected));
        }
        assert!([0.0, f64::NAN, 1025.0].iter().all(|&s| level(s).is_none()));
    }

    #[test]
    fn odd_sizes() {
        let mut g = Grid {
            level: isize::MAX,
            ..Default::default()
        };
        g.arrange([3000.0, 2500.0], 2.0, 0, 9);
        assert_eq!((g.side, g.columns), (1024.0, 2));
        g.arrange([700.0, 500.0], 1.0, 0, 9);
        assert_eq!((g.side, g.visible()), (484.0, 0..1));
        g.level = isize::MIN;
        for (area, len) in [([1.0, 1.0], 9), ([900.0, 600.0], 0), ([64.0, 1e4], 1)] {
            g.arrange(area, 1.0, 0, len);
            assert_eq!(g.visible(), 0..len.min(g.rows * g.columns));
            let next = usize::from(len > 1);
            assert_eq!((g.step_rows(1, 0), g.scroll(1, 0)), (next, next));
            g.at([5.0, 5.0]);
        }
    }
}
