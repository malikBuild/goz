//! What the title, the bar and the message say.

use crate::{
    app::{App, Status},
    args::Options,
    bar::{self, Bar},
};
use image::RgbaImage;
use std::{
    io::{Write, stderr},
    path::Path,
    time::{Duration, Instant},
};

/// How long a notice covers the file name.
const NOTICE: Duration = Duration::from_secs(4);

/// The text on screen, to draw it only when it changes.
#[derive(Clone, Default, PartialEq)]
pub struct Shown {
    title: String,
    /// Kept up to date while hidden too.
    bar: Bar,
    visible: bool,
    /// The name of the file, and why it cannot be shown.
    error: Option<[String; 2]>,
    panel: Vec<[String; 2]>,
    page: usize,
    area: [f64; 2],
}

impl Shown {
    /// Has everything drawn again.
    pub fn outdate(&mut self) {
        self.bar.scale = 0.0;
    }
}

pub fn report(o: &Options, problem: &str) {
    if !o.quiet {
        // `eprintln` would panic if nobody reads it any more.
        let _ = writeln!(stderr(), "goz: {problem}");
    }
}

impl App {
    pub fn warn(&mut self, warning: String) {
        report(&self.options, &warning);
        self.notice = Some((warning, Instant::now() + NOTICE));
        self.refresh();
    }

    /// The part of the window that is left for the image.
    pub fn area(&self) -> [f64; 2] {
        let Some(gfx) = &self.gfx else {
            return [1.0; 2];
        };
        let [w, h] = gfx.size();
        let bar = match self.show_bar {
            true => bar::height(&self.text.style, gfx.window.scale_factor()),
            false => 0,
        };
        [w, (h - f64::from(bar)).max(1.0)]
    }

    pub fn resized(&mut self) {
        let area = self.area();
        if let Some(view) = &mut self.view {
            view.resize(area);
        }
        self.moved |= self.in_grid;
        self.refresh();
    }

    /// Brings all text up to date, and asks for a redraw.
    pub fn refresh(&mut self) {
        // Between two images the scripts would only see half of the next one.
        if self.in_grid || !(self.moved || self.waiting()) {
            self.describe();
        }
        let Some(gfx) = &self.gfx else { return };
        gfx.window.request_redraw();
        // While waiting, the image on screen is still the one before.
        let mut now = self.shown.clone();
        if !matches!(self.status, Status::Waiting(_)) {
            let path = self.list.current().unwrap_or(Path::new(""));
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy().into_owned();
            now.error = match &self.status {
                Status::Broken(error) => Some([name.clone(), error.clone()]),
                _ => None,
            };
            now.title = match (&self.scripts.said[2], &*name) {
                (Some(said), _) => said.clone(),
                (_, "") => "göz".into(),
                (_, name) => format!("{name} - göz"),
            };
            now.bar.left = self.left(path);
            now.bar.right = self.right();
            now.panel = self.panel_lines();
        }
        now.bar.notice = self.notice.is_some();
        if let Some((notice, _)) = &self.notice {
            now.bar.left.clone_from(notice);
        }
        (now.visible, now.page, now.area) = (self.show_bar, self.panel.page, self.area());
        (now.bar.width, now.bar.scale) = (gfx.size()[0] as u32, gfx.window.scale_factor());
        if now != self.shown {
            self.show_text(now);
        }
    }

    fn show_text(&mut self, new: Shown) {
        let Some(gfx) = &mut self.gfx else { return };
        let (text, old) = (&mut self.text, &self.shown);
        let ([_, room], scale) = (new.area, new.bar.scale);
        let resized = (new.area, scale) != (old.area, old.bar.scale);
        if new.title != old.title {
            gfx.window.set_title(&new.title);
        }
        if resized || new.error != old.error {
            let image = new.error.as_ref();
            let image = image.map(|lines| bar::message(text, lines, new.bar.width, scale));
            let height = image.as_ref().map_or(0, RgbaImage::height);
            let y = ((room - f64::from(height)) / 2.0).round();
            gfx.renderer.set_overlay(0, image, [0.0, y]);
        }
        if resized || (new.visible, &new.bar) != (old.visible, &old.bar) {
            let image = new.visible.then(|| new.bar.draw(text));
            gfx.renderer.set_overlay(1, image, [0.0, room]);
        }
        if resized || (&new.panel, new.page) != (&old.panel, old.page) {
            let image = (!new.panel.is_empty()).then(|| {
                let (image, pages) = bar::panel(text, &new.panel, new.page, new.area, scale);
                self.panel.pages = pages;
                image
            });
            gfx.renderer.set_overlay(2, image, [0.0; 2]);
        }
        self.shown = new;
    }

    fn left(&self, path: &Path) -> String {
        let script = self.scripts.said[usize::from(self.in_grid)].as_ref();
        let mut left = path.to_string_lossy().into_owned();
        match (&self.status, &self.view) {
            _ if self.list.len() == 0 => left += "waiting for file names",
            _ if self.in_grid => left = script.unwrap_or(&left).clone(),
            (Status::Ready { incomplete }, Some(view)) => {
                match script {
                    Some(said) => left.clone_from(said),
                    None => left += &format!("   {}x{}", view.img[0], view.img[1]),
                }
                if *incomplete || self.player.as_ref().is_some_and(|p| p.broken) {
                    left += "   incomplete";
                }
            }
            (Status::Broken(_), _) => {}
            _ => left += "   loading",
        }
        left
    }

    fn right(&self) -> String {
        let mut parts = Vec::new();
        if self.scripts.prefix {
            parts.push("key for key-handler (Escape cancels)".into());
        } else if self.scripts.unwritten.is_some() {
            parts.push("running key-handler".into());
        }
        if self.options.recursive {
            parts.push("recursive".into());
        }
        // Before the first image is shown, this would only flicker.
        if !self.listed && self.opened && !self.options.stdin {
            parts.push("scanning".into());
        }
        if let Some(count) = self.count {
            parts.push(count.to_string());
        }
        if self.slideshow.on && !self.in_grid {
            parts.push(format!("{}s", self.slideshow.delay.as_secs_f32()));
        }
        for (name, value) in ["G", "B", "C"].iter().zip(self.look.tone) {
            if value != 0 {
                parts.push(format!("{name}{value:+}"));
            }
        }
        if let Status::Ready { .. } = self.status {
            if let Some(player) = &self.player
                && let (frame, total) = player.position()
                && total != Some(1)
            {
                let sign = if player.playing() { ">" } else { "||" };
                let total = total.map_or("?".into(), |n| n.to_string());
                parts.push(format!("{sign} {frame}/{total}"));
            }
            if let Some(view) = &self.view {
                parts.push(format!("{:.0}%", view.zoom * 100.0));
            }
        }
        if self.list.len() > 0 {
            let mark = if self.list.is_marked() { "* " } else { "" };
            parts.push(format!("{mark}{}/{}", self.list.number(), self.list.len()));
        }
        parts.join("   ")
    }
}
