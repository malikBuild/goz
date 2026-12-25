//! What keys and the pointer do.

use crate::{
    app::App,
    view::{self, Fit},
};
use std::time::Instant;
use winit::{
    event::MouseButton,
    event_loop::ActiveEventLoop,
    keyboard::{Key, NamedKey},
    window::Fullscreen,
};

/// A press that moves less than this is a click.
const CLICK: f64 = 4.0;

pub struct Press {
    /// Where the pointer was when the image last moved.
    pub at: [f64; 2],
    pub dragged: bool,
}

impl App {
    pub fn key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        if let Key::Character(c) = key
            && let Ok(digit) = c.parse::<u32>()
            && !self.ctrl
        {
            let count = self.count.unwrap_or(0);
            self.count = Some(count.saturating_mul(10).saturating_add(digit));
            self.refresh();
            return;
        }
        let key = match key {
            Key::Named(NamedKey::ArrowLeft) => "h",
            Key::Named(NamedKey::ArrowDown) => "j",
            Key::Named(NamedKey::ArrowUp) => "k",
            Key::Named(NamedKey::ArrowRight) => "l",
            Key::Named(NamedKey::Space) if self.ctrl => "a",
            Key::Named(NamedKey::Space) => "n",
            Key::Named(NamedKey::Backspace) => "p",
            Key::Named(NamedKey::Escape) => "",
            Key::Named(NamedKey::Enter) => "\r",
            Key::Character(c) => c.as_str(),
            // Modifier presses are keys too, and must not use up the count.
            _ => return,
        };
        let count = self.count.take();
        match (self.ctrl, key) {
            (false, "q") => event_loop.exit(),
            (false, "Q") => {
                self.pick = true;
                event_loop.exit();
            }
            (false, "\r") => self.switch(),
            _ => {
                let _ = self.in_grid && self.grid_key(key, count)
                    || self.browse(key, count)
                    || self.mark(key)
                    || self.change_look(key, count)
                    || self.in_grid
                    || self.play(key, count)
                    || self.move_view(key, count.map(f64::from));
            }
        }
        self.refresh();
    }

    /// Handles keys that change the file. Returns false for other keys.
    fn browse(&mut self, key: &str, count: Option<u32>) -> bool {
        let steps = count.unwrap_or(1) as isize;
        let number = |default| count.map_or(default, |n| (n as usize).saturating_sub(1));
        let before = self.list.number();
        match (self.ctrl, key) {
            (false, "n") => self.list.step(steps),
            (false, "p") => self.list.step(-steps),
            (false, "]") => self.list.step(steps.saturating_mul(10)),
            (false, "[") => self.list.step(steps.saturating_mul(-10)),
            (false, "N") => self.list.step_marked(steps),
            (false, "P") => self.list.step_marked(-steps),
            (false, "g") => self.list.go(0),
            (false, "G") => self.list.go(number(usize::MAX)),
            (true, "6") => self.list.go_previous(),
            (false, "D") => {
                self.list.remove();
                self.moved = true;
            }
            (false, "r") => {
                let path = self.list.current();
                self.oldest = self.loader.forget(|key| Some(&*key.0) == path);
                self.moved = true;
            }
            _ => return false,
        }
        self.moved |= self.list.number() != before;
        true
    }

    fn mark(&mut self, key: &str) -> bool {
        match (self.ctrl, key) {
            (false, "m") => self.list.toggle_mark(),
            (false, "M") => self.list.mark_range(),
            (true, "m") => self.list.invert_marks(),
            (true, "u") => self.list.clear_marks(),
            _ => return false,
        }
        true
    }

    /// Handles keys that change the look of every image, and the slideshow.
    fn change_look(&mut self, key: &str, count: Option<u32>) -> bool {
        let steps = count.unwrap_or(1).min(64) as i32;
        match (self.ctrl, key) {
            (false, "{") => self.tone(0, -steps),
            (false, "}") => self.tone(0, steps),
            (true, "g") => self.look.tone[0] = 0,
            (true, "[") => self.tone(1, -steps),
            (true, "]") => self.tone(1, steps),
            (false, "(") => self.tone(2, -steps),
            (false, ")") => self.tone(2, steps),
            (false, "a") => self.look.anti_alias ^= true,
            (false, "A") => self.look.checkerboard ^= true,
            (false, "f") => {
                if let Some(gfx) = &self.gfx {
                    let full = gfx.window.fullscreen().is_none();
                    let full = full.then_some(Fullscreen::Borderless(None));
                    gfx.window.set_fullscreen(full);
                }
            }
            (false, "b") => {
                self.show_bar ^= true;
                self.resized();
            }
            (false, "s") => {
                self.slideshow.toggle(count);
                if !self.waiting() {
                    self.slideshow.shown(Instant::now());
                }
            }
            _ => return false,
        }
        true
    }

    fn tone(&mut self, which: usize, by: i32) {
        let tone = &mut self.look.tone[which];
        *tone = (*tone + by).clamp(-32, 32);
    }

    fn play(&mut self, key: &str, count: Option<u32>) -> bool {
        let Some(player) = &mut self.player else {
            return false;
        };
        let steps = count.unwrap_or(1) as isize;
        match (self.ctrl, key) {
            (true, "a") => player.toggle(Instant::now()),
            (true, "n") => player.step(steps),
            (true, "p") => player.step(-steps),
            _ => return false,
        }
        true
    }

    fn move_view(&mut self, key: &str, count: Option<f64>) -> bool {
        let Some(view) = &mut self.view else {
            return false;
        };
        let steps = count.unwrap_or(1.0);
        let center = view.center();
        let [dx, dy] = view.win.map(|w| {
            if self.ctrl {
                w * steps
            } else {
                count.unwrap_or(w / 5.0)
            }
        });
        const EDGE: f64 = f64::INFINITY;
        match (self.ctrl, key) {
            (_, "h") => view.pan(dx, 0.0),
            (_, "j") => view.pan(0.0, -dy),
            (_, "k") => view.pan(0.0, dy),
            (_, "l") => view.pan(-dx, 0.0),
            (true, _) => return false,
            (_, "+") => view.zoom_step(steps, center),
            (_, "-") => view.zoom_step(-steps, center),
            (_, "=") => view.zoom_to(count.unwrap_or(100.0) / 100.0, center),
            (_, "w") => view.set_fit(Fit::Down),
            (_, "W") => view.set_fit(Fit::Whole),
            (_, "F") => view.set_fit(Fit::Fill),
            (_, "e") => view.set_fit(Fit::Width),
            (_, "E") => view.set_fit(Fit::Height),
            (_, "z") => view.recenter(),
            (_, "H") => view.pan(EDGE, 0.0),
            (_, "J") => view.pan(0.0, -EDGE),
            (_, "K") => view.pan(0.0, EDGE),
            (_, "L") => view.pan(-EDGE, 0.0),
            (_, "<") => view.turn(view::LEFT),
            (_, ">") => view.turn(view::RIGHT),
            (_, "?") => view.turn(view::HALF),
            (_, "|") => view.turn(view::MIRROR),
            (_, "_") => view.turn(view::FLIP),
            _ => return false,
        }
        true
    }

    pub fn pointer_moved(&mut self, to: [f64; 2]) {
        self.pointer = to;
        if self.marking.is_some() {
            self.grid_mark();
        }
        let Some(press) = &mut self.press else { return };
        let [dx, dy] = [0, 1].map(|i| to[i] - press.at[i]);
        press.dragged |= dx.hypot(dy) >= CLICK;
        if press.dragged {
            press.at = to;
            if let Some(view) = &mut self.view {
                view.pan(dx, dy);
                self.refresh();
            }
        }
    }

    pub fn pressed(&mut self, button: MouseButton) {
        match (self.in_grid, button) {
            (false, MouseButton::Left) => {
                self.press = Some(Press {
                    at: self.pointer,
                    dragged: false,
                });
            }
            (false, MouseButton::Right) => self.switch(),
            (true, MouseButton::Left) => self.grid_click(),
            (true, MouseButton::Right) => self.grid_mark(),
            _ => {}
        }
    }

    /// A click on the right third goes forward, on the left third back.
    pub fn released(&mut self, button: MouseButton) {
        if button != MouseButton::Left {
            self.marking = None;
            return;
        }
        let click = self.press.take().is_some_and(|p| !p.dragged) && !self.ctrl;
        if let (true, Some(gfx)) = (click, &self.gfx) {
            let x = self.pointer[0] / gfx.size()[0];
            if x < 1.0 / 3.0 {
                self.browse("p", None);
            } else if x > 2.0 / 3.0 {
                self.browse("n", None);
            }
        }
    }
}
