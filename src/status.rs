//! What the title, the bar and the message say.

use crate::{
    app::{App, Status},
    args::Options,
    bar::{self, Bar},
};
use std::{
    io::{Write, stderr},
    path::Path,
    time::{Duration, Instant},
};

/// How long a notice covers the file name.
const NOTICE: Duration = Duration::from_secs(4);

/// The text on screen, to draw it only when it changes.
#[derive(Default, PartialEq)]
pub struct Shown {
    title: String,
    /// Kept up to date while hidden too.
    bar: Bar,
    visible: bool,
    error: Option<String>,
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
            true => bar::height(gfx.window.scale_factor()),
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
        let Some(gfx) = &self.gfx else { return };
        gfx.window.request_redraw();
        let (size, scale) = (gfx.size(), gfx.window.scale_factor());
        let mut now = Shown {
            visible: self.show_bar,
            ..Default::default()
        };
        if let Status::Waiting(_) = self.status {
            // The image on screen is still the one before.
            now.title.clone_from(&self.shown.title);
            now.bar.clone_from(&self.shown.bar);
        } else {
            let path = self.list.current().unwrap_or(Path::new(""));
            let name = path.file_name().unwrap_or(path.as_os_str());
            now.title = name.to_string_lossy().into();
            now.bar.left = self.left(path);
            now.bar.right = self.right();
            if let Status::Broken(error) = &self.status {
                now.error = Some(error.clone());
            }
        }
        if let Some((notice, _)) = &self.notice {
            now.bar.left.clone_from(notice);
            now.bar.notice = true;
        }
        (now.bar.width, now.bar.scale) = (size[0] as u32, scale);
        if now != self.shown {
            self.show_text(now);
        }
    }

    fn show_text(&mut self, new: Shown) {
        let Some(gfx) = &mut self.gfx else { return };
        if new.title != self.shown.title {
            gfx.window.set_title(&match new.title.as_str() {
                "" => "göz".into(),
                name => format!("{name} - göz"),
            });
        }
        let bar = new.visible.then(|| new.bar.draw(&mut self.text));
        gfx.renderer.set_bar(bar);
        let message = new.error.as_ref().map(|error| {
            let lines = [new.title.as_str(), error];
            bar::message(&mut self.text, lines, new.bar.width, new.bar.scale)
        });
        gfx.renderer.set_message(message);
        self.shown = new;
    }

    fn left(&self, path: &Path) -> String {
        let mut left = path.to_string_lossy().into_owned();
        match (&self.status, &self.view) {
            _ if self.list.len() == 0 => left += "waiting for file names",
            _ if self.in_grid => {}
            (Status::Ready { incomplete }, Some(view)) => {
                left += &format!("   {}x{}", view.img[0], view.img[1]);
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
