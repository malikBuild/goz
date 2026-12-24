//! Zoom and pan arithmetic. All lengths are physical window pixels.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    /// Shrink large images, keep small ones at 100%.
    Down,
    Whole,
    Fill,
    Width,
    Height,
    /// Zoom chosen by the user; resizing the window leaves it alone.
    Free,
}

const STEP: f64 = 1.25;
const MAX_ZOOM: f64 = 64.0;

pub struct View {
    pub win: [f64; 2],
    pub img: [f64; 2],
    pub zoom: f64,
    /// Top-left corner of the image, relative to the window.
    pub pos: [f64; 2],
    fit: Fit,
}

impl View {
    pub fn new(win: [f64; 2], img: [f64; 2]) -> Self {
        let mut view = View {
            win,
            img,
            zoom: 1.0,
            pos: [0.0; 2],
            fit: Fit::Down,
        };
        view.set_fit(Fit::Down);
        view
    }

    /// Shows another image from its top-left corner, with the same fit or zoom.
    pub fn set_image(&mut self, img: [f64; 2]) {
        self.img = img;
        let fit = self.fit;
        self.zoom_to(self.fit_zoom(fit), [0.0; 2]);
        self.fit = fit;
        self.pan(f64::INFINITY, f64::INFINITY);
    }

    fn fit_zoom(&self, fit: Fit) -> f64 {
        let [x, y] = [0, 1].map(|i| self.win[i] / self.img[i]);
        match fit {
            Fit::Down => x.min(y).min(1.0),
            Fit::Whole => x.min(y),
            Fit::Fill => x.max(y),
            Fit::Width => x,
            Fit::Height => y,
            Fit::Free => self.zoom,
        }
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.zoom_to(self.fit_zoom(fit), self.center());
        self.fit = fit;
    }

    pub fn resize(&mut self, win: [f64; 2]) {
        // Keep the image point at the window centre where it is.
        for (i, &new) in win.iter().enumerate() {
            self.pos[i] += (new - self.win[i]) / 2.0;
        }
        self.win = win;
        self.set_fit(self.fit);
    }

    pub fn center(&self) -> [f64; 2] {
        self.win.map(|w| w / 2.0)
    }

    /// Zooms while keeping the image point under `at` in place.
    pub fn zoom_to(&mut self, zoom: f64, at: [f64; 2]) {
        let min = self.fit_zoom(Fit::Down).min(0.01);
        let zoom = zoom.clamp(min, MAX_ZOOM.max(self.fit_zoom(Fit::Fill)));
        for (pos, at) in self.pos.iter_mut().zip(at) {
            *pos = at - (at - *pos) * zoom / self.zoom;
        }
        self.zoom = zoom;
        self.fit = Fit::Free;
        self.clamp();
    }

    /// Zooms by `steps` (negative is out), stopping at 100% on the way past it.
    pub fn zoom_step(&mut self, steps: f64, at: [f64; 2]) {
        let zoom = self.zoom * STEP.powf(steps);
        let crosses = (self.zoom - 1.0) * (zoom - 1.0) < 0.0;
        // The tolerance absorbs rounding, so 100% is never missed or repeated.
        let near = (zoom - 1.0).abs() < 1e-6;
        self.zoom_to(if crosses || near { 1.0 } else { zoom }, at);
    }

    /// Moves the image by a distance; infinities go to the edges.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.pos[0] += dx;
        self.pos[1] += dy;
        self.clamp();
    }

    pub fn recenter(&mut self) {
        self.pos = [0, 1].map(|i| (self.win[i] - self.img[i] * self.zoom) / 2.0);
    }

    /// Centres the image along an axis it does not fill, otherwise leaves no gap.
    fn clamp(&mut self) {
        for i in 0..2 {
            let gap = self.win[i] - self.img[i] * self.zoom;
            self.pos[i] = if gap >= 0.0 {
                gap / 2.0
            } else {
                self.pos[i].clamp(gap, 0.0)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f64; 2], b: [f64; 2]) {
        assert!((0..2).all(|i| (a[i] - b[i]).abs() < 1e-6), "{a:?} != {b:?}");
    }

    #[test]
    fn opens_large_images_shrunk_and_small_ones_at_100() {
        let large = View::new([800.0, 600.0], [4000.0, 2000.0]);
        assert_eq!(large.zoom, 0.2);
        near(large.pos, [0.0, 100.0]);
        let small = View::new([800.0, 600.0], [100.0, 50.0]);
        assert_eq!(small.zoom, 1.0);
        near(small.pos, [350.0, 275.0]);
    }

    #[test]
    fn fit_modes() {
        let mut v = View::new([800.0, 600.0], [400.0, 200.0]);
        for (fit, zoom) in [
            (Fit::Down, 1.0),
            (Fit::Whole, 2.0),
            (Fit::Fill, 3.0),
            (Fit::Width, 2.0),
            (Fit::Height, 3.0),
        ] {
            v.set_fit(fit);
            assert_eq!(v.zoom, zoom, "{fit:?}");
        }
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut v = View::new([800.0, 600.0], [4000.0, 3000.0]);
        let at = [200.0, 150.0];
        let point = |v: &View| [0, 1].map(|i| (at[i] - v.pos[i]) / v.zoom);
        let before = point(&v);
        v.zoom_step(3.0, at);
        near(point(&v), before);
    }

    #[test]
    fn steps_stop_at_100_percent() {
        let mut v = View::new([800.0, 600.0], [1000.0, 600.0]);
        assert_eq!(v.zoom, 0.8);
        v.zoom_step(2.0, v.center());
        assert_eq!(v.zoom, 1.0);
        v.zoom_step(1.0, v.center());
        assert_eq!(v.zoom, 1.25);
        v.zoom_step(-1.0, v.center());
        assert_eq!(v.zoom, 1.0);
    }

    #[test]
    fn pan_stops_at_the_edges() {
        let mut v = View::new([800.0, 600.0], [1000.0, 500.0]);
        v.zoom_to(1.0, v.center());
        near(v.pos, [-100.0, 50.0]);
        v.pan(f64::INFINITY, f64::NEG_INFINITY);
        near(v.pos, [0.0, 50.0]);
        v.pan(f64::NEG_INFINITY, 0.0);
        near(v.pos, [-200.0, 50.0]);
        v.recenter();
        near(v.pos, [-100.0, 50.0]);
    }

    #[test]
    fn resize_refits_only_in_a_fit_mode() {
        let mut v = View::new([800.0, 600.0], [1600.0, 1200.0]);
        v.resize([400.0, 300.0]);
        assert_eq!(v.zoom, 0.25);
        v.zoom_to(2.0, v.center());
        v.resize([800.0, 600.0]);
        assert_eq!(v.zoom, 2.0);
        near(v.pos, [-1200.0, -900.0]);
    }

    #[test]
    fn another_image_keeps_the_fit_or_zoom() {
        let mut v = View::new([800.0, 600.0], [1600.0, 1200.0]);
        v.set_image([8000.0, 600.0]);
        assert_eq!(v.zoom, 0.1);
        v.zoom_to(1.0, v.center());
        v.set_image([1000.0, 700.0]);
        assert_eq!(v.zoom, 1.0);
        near(v.pos, [0.0, 0.0]);
    }

    #[test]
    fn extreme_images_stay_finite() {
        let mut v = View::new([1.0, 1.0], [65535.0, 1.0]);
        v.zoom_step(-9999.0, v.center());
        v.zoom_step(9999.0, v.center());
        assert!(v.zoom.is_finite() && v.pos.iter().all(|p| p.is_finite()));
    }
}
