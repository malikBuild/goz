mod color;
mod decode;
mod jxl;
mod list;
mod loader;
mod player;
mod render;
mod runner;
mod view;
mod window;

use list::List;
use loader::{Loaded, Loader, Outcome};
use player::{Player, Stream};
use std::{
    error::Error,
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};
use view::{Fit, View};
use window::Gfx;
use winit::{
    application::ApplicationHandler,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, NamedKey},
    window::{Fullscreen, WindowId},
};

/// How long the previous image stays before "loading" is shown.
const PATIENCE: Duration = Duration::from_millis(150);
/// A press that moves less than this is a click.
const CLICK: f64 = 4.0;

const USAGE: &str = "usage: goz [--siblings=no] [--no-animate] FILE|DIRECTORY...";

enum Event {
    Listed(Vec<PathBuf>),
    Loaded(Loaded),
    /// An animation has more frames ready.
    Decoded,
}

/// What the window shows for the current file.
enum Status {
    /// Still the image before this one, or nothing yet; blank after `PATIENCE`.
    Waiting(Instant),
    Loading,
    Ready {
        incomplete: bool,
    },
    Broken(String),
}

struct Press {
    /// Where the pointer was when the image last moved.
    at: [f64; 2],
    dragged: bool,
}

struct App {
    proxy: EventLoopProxy<Event>,
    list: List,
    loader: Loader,
    /// Results with a lower id predate a reload.
    oldest: u64,
    status: Status,
    /// The current file changed. It is loaded once per batch of events, so that
    /// held keys do not queue up behind slow uploads.
    moved: bool,
    /// The list is complete.
    listed: bool,
    opened: bool,
    gfx: Option<Gfx>,
    visible: bool,
    view: Option<View>,
    title: String,
    /// Animations start by themselves.
    animate: bool,
    player: Option<Player>,
    /// The last frame reached the screen. Wayland holds back redraws of a
    /// hidden window, and its animation then waits too.
    drawn: bool,
    count: Option<u32>,
    ctrl: bool,
    press: Option<Press>,
    pointer: [f64; 2],
    error: Option<String>,
}

fn main() -> ExitCode {
    let mut files = Vec::new();
    let mut siblings = true;
    let mut animate = true;
    let mut options = true;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--") if options => options = false,
            Some("--siblings") if options => siblings = true,
            Some("--siblings=no") if options => siblings = false,
            Some("--no-animate") if options => animate = false,
            Some(s) if options && s.len() > 1 && s.starts_with('-') => {
                eprintln!("goz: unknown option {s}\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    match run(files, siblings, animate) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("goz: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(files: Vec<PathBuf>, siblings: bool, animate: bool) -> Result<ExitCode, Box<dyn Error>> {
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let loader = Loader::new(move |loaded| proxy.send_event(Event::Loaded(loaded)).is_ok());

    // The first file need not wait for the scan.
    let first = files.first().filter(|f| !f.is_dir()).cloned();
    let mut app = App {
        proxy: event_loop.create_proxy(),
        list: List::new(first.into_iter().collect()),
        loader,
        oldest: 0,
        status: Status::Waiting(Instant::now() + PATIENCE),
        moved: false,
        listed: false,
        opened: false,
        gfx: None,
        visible: false,
        view: None,
        title: String::new(),
        animate,
        player: None,
        drawn: true,
        count: None,
        ctrl: false,
        press: None,
        pointer: [0.0; 2],
        error: None,
    };
    app.load();
    let proxy = event_loop.create_proxy();
    // Sending fails only if the window has already closed.
    thread::spawn(move || proxy.send_event(Event::Listed(list::scan(files, siblings))));
    event_loop.run_app(&mut app)?;
    match (app.error, app.status) {
        (Some(e), _) => Err(e.into()),
        // Already reported, but nothing could be opened.
        (_, Status::Broken(_)) if !app.opened => Ok(ExitCode::FAILURE),
        _ => Ok(ExitCode::SUCCESS),
    }
}

impl App {
    /// Shows the current file, now if it is in memory and otherwise when decoded.
    fn load(&mut self) {
        let Some(path) = self.list.current().map(Path::to_path_buf) else {
            return;
        };
        if let Some(outcome) = self.loader.get(&path) {
            return self.show(outcome);
        }
        self.loader.want(Some(path), self.list.neighbours());
        // Skipping quickly through files must not postpone "loading".
        if !self.waiting() {
            self.status = Status::Waiting(Instant::now() + PATIENCE);
        }
        self.refresh();
    }

    fn waiting(&self) -> bool {
        matches!(self.status, Status::Waiting(_) | Status::Loading)
    }

    fn reveal(&mut self) {
        if let (false, Some(gfx)) = (self.visible, &self.gfx) {
            gfx.window.set_visible(true);
            gfx.window.request_redraw();
            self.visible = true;
        }
    }

    fn show(&mut self, outcome: Outcome) {
        let Some(gfx) = &mut self.gfx else { return };
        self.moved = false;
        self.loader.want(None, self.list.neighbours());
        let result = outcome.and_then(|picture| {
            gfx.renderer.upload(&picture.frames[0].image)?;
            Ok(picture)
        });
        match result {
            Ok(picture) => {
                let (w, h) = picture.frames[0].image.dimensions();
                let img = [w, h].map(f64::from);
                match &mut self.view {
                    Some(view) => view.set_image(img),
                    view => *view = Some(View::new(gfx.size(), img)),
                }
                let incomplete = picture.incomplete;
                self.status = Status::Ready { incomplete };
                self.opened = true;
                let path = self.list.current().unwrap_or(Path::new("")).to_path_buf();
                let proxy = self.proxy.clone();
                let open = move |skip| {
                    let proxy = proxy.clone();
                    // Sending fails only if the window has already closed.
                    let wake = move || drop(proxy.send_event(Event::Decoded));
                    Stream::start(path.clone(), skip, wake)
                };
                self.player = Player::new(&picture, open, self.animate, Instant::now());
            }
            Err(e) => self.fail(e),
        }
        self.refresh();
    }

    fn fail(&mut self, error: String) {
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.clear();
        }
        self.player = None;
        let path = self.list.current().unwrap_or(Path::new(""));
        eprintln!("goz: {}: {error}", path.display());
        self.status = Status::Broken(error);
    }

    /// Shows the next frame of an animation, if it is time.
    fn animate(&mut self) {
        let (Some(gfx), Some(player), true) = (&mut self.gfx, &mut self.player, self.drawn) else {
            return;
        };
        let frame = player.tick(Instant::now());
        if let (Some(picture), Some(path)) = (player.take_picture(), self.list.current()) {
            self.loader.keep(path, picture);
        }
        let Some(frame) = frame else { return };
        self.drawn = false;
        if let Err(e) = gfx.renderer.upload(&frame.image) {
            self.fail(e);
        }
        self.refresh();
    }

    /// Updates the title and asks for a redraw.
    fn refresh(&mut self) {
        let Some(gfx) = &self.gfx else { return };
        gfx.window.request_redraw();
        let state = match (&self.status, &self.view) {
            // The title still belongs to the image on screen.
            (Status::Waiting(_), _) => return,
            (Status::Broken(e), _) => e.clone(),
            (Status::Ready { incomplete }, Some(view)) => {
                let [w, h] = view.img;
                let mut state = format!("{w}x{h} - {:.0}%", view.zoom * 100.0);
                let player = self.player.as_ref();
                if let Some((frame, total)) = player.and_then(Player::paused_at) {
                    let total = total.map_or("?".into(), |n| n.to_string());
                    state += &format!(" - paused {frame}/{total}");
                }
                if *incomplete || player.is_some_and(|p| p.broken) {
                    state += " - incomplete";
                }
                state
            }
            _ => "loading".into(),
        };
        let Some(path) = self.list.current() else {
            return;
        };
        let name = path.file_name().unwrap_or(path.as_os_str());
        let title = format!(
            "{} - {state} - {}/{} - göz",
            name.to_string_lossy(),
            self.list.number(),
            self.list.len()
        );
        if title != self.title {
            gfx.window.set_title(&title);
            self.title = title;
        }
    }

    fn draw(&self) -> Result<(), Box<dyn Error>> {
        // On Wayland, drawing is what makes the window appear.
        if let (true, Some(gfx)) = (self.visible, &self.gfx) {
            let broken = matches!(self.status, Status::Broken(_));
            gfx.renderer.draw(self.view.as_ref(), broken);
            gfx.present()?;
        }
        Ok(())
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        if let Key::Character(c) = key
            && let Ok(digit) = c.parse::<u32>()
            && !self.ctrl
        {
            let count = self.count.unwrap_or(0);
            self.count = Some(count.saturating_mul(10).saturating_add(digit));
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
            Key::Character(c) => c.as_str(),
            // Modifier presses are keys too, and must not use up the count.
            _ => return,
        };
        let count = self.count.take();
        if !self.ctrl && key == "q" {
            event_loop.exit();
        } else if self.ctrl && matches!(key, "a" | "n" | "p") {
            self.play(key, count.unwrap_or(1) as isize);
        } else if !self.browse(key, count) {
            self.move_view(key, count.map(f64::from));
        } else if self.list.len() == 0 {
            event_loop.exit();
        }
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
            (false, "g") => self.list.go(0),
            (false, "G") => self.list.go(number(usize::MAX)),
            (true, "6") => self.list.go_previous(),
            (false, "D") => {
                self.list.remove();
                self.moved = true;
            }
            (false, "r") => {
                if let Some(path) = self.list.current() {
                    self.oldest = self.loader.forget(path);
                    self.moved = true;
                }
            }
            _ => return false,
        }
        self.moved |= self.list.number() != before;
        true
    }

    fn play(&mut self, key: &str, steps: isize) {
        let Some(player) = &mut self.player else {
            return;
        };
        match key {
            "a" => player.toggle(Instant::now()),
            "n" => player.step(steps),
            _ => player.step(-steps),
        }
        self.refresh();
    }

    fn move_view(&mut self, key: &str, count: Option<f64>) {
        let (Some(gfx), Some(view)) = (&self.gfx, &mut self.view) else {
            return;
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
            (true, _) => return,
            (_, "f") => {
                let full = gfx.window.fullscreen().is_none();
                gfx.window
                    .set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
            }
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
            _ => return,
        }
        self.refresh();
    }

    fn pointer_moved(&mut self, to: [f64; 2]) {
        self.pointer = to;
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

    /// A click on the right third goes forward, on the left third back.
    fn released(&mut self) {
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

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_none() {
            match Gfx::new(event_loop) {
                Ok(gfx) => self.gfx = Some(gfx),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        match event {
            Event::Listed(files) if files.is_empty() => {
                self.error = Some("no images found".into());
            }
            Event::Listed(files) => {
                let started = self.list.current().is_some();
                self.list.replace(files);
                self.listed = true;
                if !started {
                    self.moved = true;
                } else if !self.waiting() {
                    self.loader.want(None, self.list.neighbours());
                    self.refresh();
                }
            }
            // The next frame is taken before going to sleep.
            Event::Decoded => {}
            Event::Loaded(l) => {
                if self.waiting() && l.id >= self.oldest && self.list.current() == Some(&l.path) {
                    self.show(l.outcome);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                self.drawn = true;
                if let Err(e) = self.draw() {
                    self.error = Some(e.to_string());
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(gfx) = &self.gfx {
                    gfx.resized();
                    if let Some(view) = &mut self.view {
                        view.resize(gfx.size());
                    }
                }
                self.refresh();
            }
            WindowEvent::ModifiersChanged(m) => self.ctrl = m.state().control_key(),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        state: ElementState::Pressed,
                        logical_key,
                        ..
                    },
                ..
            } => self.key(event_loop, &logical_key),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.press = Some(Press {
                        at: self.pointer,
                        dragged: false,
                    });
                }
                ElementState::Released => self.released(),
            },
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position.into()),
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    // Touchpads report pixels.
                    MouseScrollDelta::PixelDelta(p) => p.y / 50.0,
                };
                if let Some(view) = &mut self.view {
                    view.zoom_step(steps, self.pointer);
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if std::mem::take(&mut self.moved) {
            self.player = None;
            self.load();
        }
        self.animate();
        // A bad file is fatal only if there is no other to move on to.
        let broken = matches!(self.status, Status::Broken(_));
        let hopeless = broken && !self.opened && self.listed && self.list.len() == 1;
        if self.error.is_some() || hopeless {
            return event_loop.exit();
        }
        if let Status::Waiting(until) = self.status {
            if until > Instant::now() {
                return event_loop.set_control_flow(ControlFlow::WaitUntil(until));
            }
            self.status = Status::Loading;
            if let Some(gfx) = &mut self.gfx {
                gfx.renderer.clear();
            }
            self.refresh();
        }
        let player = self.player.as_ref().filter(|_| self.drawn);
        let due = player.and_then(Player::deadline);
        event_loop.set_control_flow(due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
        if self.listed || !broken {
            self.reveal();
        }
    }
}
