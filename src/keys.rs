//! What keys and the pointer do.

use crate::{
    app::App,
    bindings::{Action, IMAGE, MOUSE, THUMBS, key_name, with_mods},
    overlay::Topic,
    view::{self, Fit},
    watch,
};
use std::{path::PathBuf, time::Instant};
use winit::{
    event::{KeyEvent, MouseButton},
    keyboard::KeyLocation,
    platform::modifier_supplement::KeyEventExtModifierSupplement,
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
    /// The section of the settings with the keys in use.
    pub fn keys(&self) -> &'static str {
        if self.in_grid { THUMBS } else { IMAGE }
    }

    pub fn key(&mut self, event: &KeyEvent) {
        let plain = event.key_without_modifiers();
        let name = |keypad| key_name(&event.logical_key, &plain, keypad, self.mods);
        // Modifier presses are keys too, and must not use up the count.
        let Some(key) = name(event.location == KeyLocation::Numpad) else {
            return;
        };
        if self.scripts.prefix {
            // Ctrl-x still held down is not the key to send.
            if !event.repeat {
                self.scripts.prefix = false;
                if key != "Escape" {
                    self.send_key(&key);
                }
            }
        } else if let Ok(digit) = key.trim_start_matches("KP_").parse::<u32>() {
            let count = self.count.unwrap_or(0);
            self.count = Some(count.saturating_mul(10).saturating_add(digit));
        } else {
            let bound = |key: &str| self.options.keys.find(self.keys(), key);
            let action = bound(&key).or_else(|| bound(&name(false)?));
            let count = self.count.take();
            let busy = count.is_some() || self.panel.open.is_some();
            if key == "Escape" && busy {
                self.panel.open = None;
            } else if let Some(action) = action {
                self.act(action, count);
            }
        }
        self.refresh();
    }

    fn act(&mut self, action: Action, count: Option<u32>) {
        match action {
            "quit" => self.quit = true,
            "pick-and-quit" => (self.quit, self.pick) = (true, true),
            "switch-mode" => self.switch(),
            "recursive" => self.toggle_recursive(),
            "help" => self.panel.toggle(Topic::Help),
            "info" => self.panel.toggle(Topic::Info),
            "key-handler" => match self.scripts.unwritten {
                Some(_) => self.warn("key-handler is still running".into()),
                None => self.scripts.prefix = true,
            },
            _ => {
                let _ = self.in_grid && self.grid_key(action, count)
                    || self.browse(action, count)
                    || self.mark(action)
                    || self.change_look(action, count)
                    || self.in_grid
                    || self.play(action, count)
                    || self.move_view(action, count.map(f64::from));
            }
        }
    }

    /// Handles actions that change the file. Returns false for others.
    fn browse(&mut self, action: Action, count: Option<u32>) -> bool {
        let steps = count.unwrap_or(1) as isize;
        let number = |default| count.map_or(default, |n| (n as usize).saturating_sub(1));
        let before = self.list.number();
        match action {
            "next" => self.list.step(steps),
            "previous" => self.list.step(-steps),
            "next-10" => self.list.step(steps.saturating_mul(10)),
            "previous-10" => self.list.step(steps.saturating_mul(-10)),
            "next-marked" => self.list.step_marked(steps),
            "previous-marked" => self.list.step_marked(-steps),
            "first" => self.list.go(0),
            "last" => self.list.go(number(usize::MAX)),
            "last-viewed" => self.list.go_previous(),
            "remove" => {
                self.list.remove();
                self.moved = true;
            }
            "reload" => {
                let path = self.list.current().map(PathBuf::from);
                self.oldest = self.loader.forget(|key| Some(&key.0) == path.as_ref());
                let gone = path.filter(|path| watch::stamp(path).is_none());
                self.list.forget(&gone.into_iter().collect());
                self.moved = true;
            }
            _ => return false,
        }
        self.moved |= self.list.number() != before;
        true
    }

    fn mark(&mut self, action: Action) -> bool {
        match action {
            "mark" => self.list.toggle_mark(),
            "mark-range" => self.list.mark_range(),
            "invert-marks" => self.list.invert_marks(),
            "clear-marks" => self.list.clear_marks(),
            _ => return false,
        }
        true
    }

    /// Handles actions that change the look of every image, and the slideshow.
    fn change_look(&mut self, action: Action, count: Option<u32>) -> bool {
        let steps = count.unwrap_or(1).min(64) as i32;
        match action {
            "gamma-down" => self.tone(0, -steps),
            "gamma-up" => self.tone(0, steps),
            "gamma-reset" => self.look.tone[0] = 0,
            "brightness-down" => self.tone(1, -steps),
            "brightness-up" => self.tone(1, steps),
            "contrast-down" => self.tone(2, -steps),
            "contrast-up" => self.tone(2, steps),
            "anti-alias" => self.look.anti_alias ^= true,
            "checkerboard" => self.look.checkerboard ^= true,
            "fullscreen" => {
                if let Some(gfx) = &self.gfx {
                    let full = gfx.window.fullscreen().is_none();
                    let full = full.then_some(Fullscreen::Borderless(None));
                    gfx.window.set_fullscreen(full);
                }
            }
            "bar" => {
                self.show_bar ^= true;
                self.resized();
            }
            "slideshow" => {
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

    fn play(&mut self, action: Action, count: Option<u32>) -> bool {
        let Some(player) = &mut self.player else {
            return false;
        };
        let steps = count.unwrap_or(1) as isize;
        match action {
            "play" => player.toggle(Instant::now()),
            "next-frame" => player.step(steps),
            "previous-frame" => player.step(-steps),
            _ => return false,
        }
        true
    }

    fn move_view(&mut self, action: Action, count: Option<f64>) -> bool {
        let Some(view) = &mut self.view else {
            return false;
        };
        let steps = count.unwrap_or(1.0);
        let center = view.center();
        let [dx, dy] = view.win.map(|w| count.unwrap_or(w / 5.0));
        let [w, h] = view.win.map(|w| w * steps);
        const EDGE: f64 = f64::INFINITY;
        match action {
            "left" => view.pan(dx, 0.0),
            "down" => view.pan(0.0, -dy),
            "up" => view.pan(0.0, dy),
            "right" => view.pan(-dx, 0.0),
            "screen-left" => view.pan(w, 0.0),
            "screen-down" => view.pan(0.0, -h),
            "screen-up" => view.pan(0.0, h),
            "screen-right" => view.pan(-w, 0.0),
            "zoom-in" => view.zoom_step(steps, center),
            "zoom-out" => view.zoom_step(-steps, center),
            "zoom-100" => view.zoom_to(count.unwrap_or(100.0) / 100.0, center),
            "fit-down" => view.set_fit(Fit::Down),
            "fit-whole" => view.set_fit(Fit::Whole),
            "fit-fill" => view.set_fit(Fit::Fill),
            "fit-width" => view.set_fit(Fit::Width),
            "fit-height" => view.set_fit(Fit::Height),
            "center" => view.recenter(),
            "edge-left" => view.pan(EDGE, 0.0),
            "edge-down" => view.pan(0.0, -EDGE),
            "edge-up" => view.pan(0.0, EDGE),
            "edge-right" => view.pan(-EDGE, 0.0),
            "turn-left" => view.turn(view::LEFT),
            "turn-right" => view.turn(view::RIGHT),
            "turn-around" => view.turn(view::HALF),
            "mirror" => view.turn(view::MIRROR),
            "flip" => view.turn(view::FLIP),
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

    /// The action that the settings give to a button, with the modifiers held.
    fn bound(&self, button: &str) -> Option<Action> {
        let name = with_mods(self.mods, button);
        self.options.keys.find(MOUSE, &name)
    }

    pub fn pressed(&mut self, button: MouseButton) {
        // The settings use the names of winit.
        if let Some(action) = self.bound(&format!("{button:?}").to_lowercase()) {
            let count = self.count.take();
            self.act(action, count);
            return self.refresh();
        }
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
        let click = self.press.take().is_some_and(|p| !p.dragged) && !self.mods[0];
        if let (true, Some(gfx)) = (click, &self.gfx) {
            let x = self.pointer[0] / gfx.size()[0];
            if x < 1.0 / 3.0 {
                self.browse("previous", None);
            } else if x > 2.0 / 3.0 {
                self.browse("next", None);
            }
        }
    }

    pub fn wheel(&mut self, steps: f64) {
        let name = if steps > 0.0 {
            "wheel-up"
        } else {
            "wheel-down"
        };
        if let Some(action) = self.bound(name) {
            // Touchpads send small parts of a step.
            self.wheel += steps;
            if self.wheel.abs() >= 1.0 {
                self.wheel = 0.0;
                self.act(action, None);
            }
        } else if self.in_grid {
            self.grid_wheel(steps);
        } else if let Some(view) = &mut self.view {
            view.zoom_step(steps, self.pointer);
        }
        self.refresh();
    }
}
