//! The panel over the image: file details, or the keys.

use crate::app::{App, Status};
use std::{
    collections::VecDeque,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Topic {
    Info,
    Help,
}

const SECOND: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Panel {
    pub open: Option<Topic>,
    pub page: usize,
    pub pages: usize,
    /// When something was drawn within the last second.
    frames: VecDeque<Instant>,
    /// The next frame only says "idle", and does not count.
    idle: bool,
}

impl Panel {
    /// Opens it, turns to its next page, or closes it after the last.
    pub fn toggle(&mut self, topic: Topic) {
        self.page += 1;
        if self.open != Some(topic) {
            (self.open, self.page) = (Some(topic), 0);
        } else if self.page >= self.pages {
            self.open = None;
        }
    }

    pub fn drawn(&mut self, now: Instant) {
        if !std::mem::take(&mut self.idle) {
            self.frames.push_back(now);
            // A little less, or one more would count whenever it is early.
            let long = SECOND - Duration::from_millis(10);
            self.frames.retain(|frame| *frame + long > now);
        }
    }

    /// When nothing will have moved for a second.
    pub fn due(&self) -> Option<Instant> {
        let info = self.open == Some(Topic::Info);
        self.frames.back().filter(|_| info).map(|t| *t + SECOND)
    }

    /// Returns whether that is just now.
    pub fn rests(&mut self, now: Instant) -> bool {
        let rests = self.due().is_some_and(|due| due <= now);
        if rests {
            self.frames.clear();
            self.idle = true;
        }
        rests
    }
}

impl App {
    /// What the open panel says: labels or keys, and what belongs to them.
    pub fn panel_lines(&self) -> Vec<[String; 2]> {
        let path = self.list.current().unwrap_or(Path::new(""));
        match self.panel.open {
            Some(Topic::Help) => return self.options.keys.help(self.keys()),
            Some(Topic::Info) if !self.in_grid => {}
            _ => return Vec::new(),
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        let position = format!("{} of {}", self.list.number(), self.list.len());
        let mut lines = vec![
            ("Name", name.to_string_lossy().into_owned()),
            ("Position", position),
        ];
        if let (Status::Ready { .. }, Some(view)) = (&self.status, &self.view) {
            let bytes = self.watch.read.map_or(0, |(_, bytes, _)| bytes);
            let drawn = match self.panel.frames.len() {
                0 => "idle".into(),
                n => format!("{n} fps"),
            };
            lines.extend([
                ("Format", self.about.format.clone()),
                ("Pixels", format!("{} x {}", view.img[0], view.img[1])),
                ("Size", format!("{:.1} kB", bytes as f64 / 1000.0)),
                ("Zoom", format!("{:.0}%", view.zoom * 100.0)),
                ("Drawing", drawn),
            ]);
            if let Some(player) = &self.player {
                let (at, total) = player.position();
                let total = total.map_or("?".into(), |n| n.to_string());
                let text = format!("frame {at}/{total}, {:.1} fps", player.rate());
                lines.push(("Animation", text));
            }
            lines.extend(self.about.notes.iter().cloned());
        }
        let lines = lines.into_iter().map(|(label, text)| [label.into(), text]);
        lines.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_frames_of_one_second() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut panel = Panel {
            open: Some(Topic::Info),
            ..Default::default()
        };
        assert!(panel.due().is_none() && !panel.rests(start));
        for i in 0..100 {
            panel.drawn(at(i * 40 + 1 - i % 2));
        }
        assert_eq!(panel.frames.len(), 25);
        assert_eq!(panel.due(), Some(at(4960)));
        assert!(!panel.rests(at(4959)) && panel.rests(at(4960)));
        panel.drawn(at(4961));
        assert_eq!(panel.due(), None, "saying so does not count");
        panel.drawn(at(9000));
        assert_eq!(panel.frames.len(), 1);
    }

    #[test]
    fn one_key_opens_turns_pages_and_closes() {
        let mut panel = Panel::default();
        let mut press = |topic| {
            panel.toggle(topic);
            panel.pages = 2;
            (panel.open == Some(topic)).then_some(panel.page)
        };
        let pages = [Topic::Help; 4].map(&mut press);
        assert_eq!(pages, [Some(0), Some(1), None, Some(0)]);
        assert_eq!(press(Topic::Info), Some(0));
    }
}
