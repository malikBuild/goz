//! The state of the viewer, and how it reacts to events.

use crate::{
    args::Options,
    keys::Press,
    list::List,
    loader::{Loaded, Loader, Outcome},
    player::{Player, Stream},
    render::Look,
    scan::{Found, is_dir, scan},
    slideshow::Slideshow,
    status::Shown,
    text::{Text, find_font},
    view::View,
    window::Gfx,
};
use ab_glyph::FontVec;
use std::{
    error::Error,
    io::{Write, stdin, stdout},
    path::Path,
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    platform::wayland::ActiveEventLoopExtWayland,
    window::WindowId,
};

/// How long the previous image stays before "loading" is shown.
const PATIENCE: Duration = Duration::from_millis(150);

enum Event {
    Found(Found),
    /// The list is complete.
    Listed,
    Font(Option<FontVec>),
    Loaded(Loaded),
    /// An animation has more frames ready.
    Decoded,
}

/// What the window shows for the current file.
pub enum Status {
    /// Still the image before this one, or nothing yet; blank after `PATIENCE`.
    Waiting(Instant),
    Loading,
    Ready {
        incomplete: bool,
    },
    Broken(String),
}

pub struct App {
    pub options: Options,
    proxy: EventLoopProxy<Event>,
    pub list: List,
    pub loader: Loader,
    /// Results with a lower id predate a reload.
    pub oldest: u64,
    pub status: Status,
    /// The current file changed. It is loaded once per batch of events, so that
    /// held keys do not queue up behind slow uploads.
    pub moved: bool,
    /// The list is complete.
    pub listed: bool,
    opened: bool,
    pub gfx: Option<Gfx>,
    visible: bool,
    pub view: Option<View>,
    pub look: Look,
    pub text: Text,
    pub show_bar: bool,
    pub shown: Shown,
    pub notice: Option<(String, Instant)>,
    pub slideshow: Slideshow,
    pub player: Option<Player>,
    /// The last frame reached the screen. Wayland holds back redraws of a
    /// hidden window, and its animation then waits too.
    drawn: bool,
    pub count: Option<u32>,
    pub ctrl: bool,
    pub press: Option<Press>,
    pub pointer: [f64; 2],
    /// Print the current file if none is marked.
    pub pick: bool,
    error: Option<String>,
}

pub fn run(options: Options) -> Result<ExitCode, Box<dyn Error>> {
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let loader = Loader::new(move |loaded| proxy.send_event(Event::Loaded(loaded)).is_ok());

    let proxy = event_loop.create_proxy();
    let text = Text::new(move |c| {
        let proxy = proxy.clone();
        thread::spawn(move || proxy.send_event(Event::Font(find_font(c))));
    });

    // The first file need not wait for the scan.
    let first = options.files.first().filter(|f| !is_dir(f, &options));
    let first = first.filter(|_| !options.stdin && options.start.is_none());
    let mut app = App {
        proxy: event_loop.create_proxy(),
        list: List::new(first.cloned().into_iter().collect()),
        loader,
        oldest: 0,
        status: Status::Waiting(Instant::now() + PATIENCE),
        moved: false,
        listed: false,
        opened: false,
        gfx: None,
        visible: false,
        view: None,
        look: Look {
            anti_alias: options.anti_alias,
            checkerboard: options.checkerboard,
            tone: [options.gamma, 0, 0],
        },
        text,
        show_bar: options.bar,
        shown: Shown::default(),
        notice: None,
        slideshow: Slideshow::new(options.slideshow),
        player: None,
        drawn: true,
        count: None,
        ctrl: false,
        press: None,
        pointer: [0.0; 2],
        pick: false,
        error: None,
        options: options.clone(),
    };
    app.load();
    let proxy = event_loop.create_proxy();
    thread::spawn(move || {
        // Sending fails only if the window has already closed.
        let send = |event| drop(proxy.send_event(event));
        scan(&options, stdin(), &|found| send(Event::Found(found)));
        send(Event::Listed);
    });
    event_loop.run_app(&mut app)?;
    if app.options.stdout {
        let end = if app.options.null { 0 } else { b'\n' };
        let paths = app.list.marked(end, app.pick);
        let mut stdout = stdout();
        let written = stdout.write_all(&paths).and_then(|()| stdout.flush());
        written.map_err(|e| format!("stdout: {e}"))?;
    }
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
            if !self.waiting() {
                self.blank();
            }
            return;
        };
        if let Some(outcome) = self.loader.get(&path) {
            return self.show(outcome);
        }
        self.loader.want(Some(path), self.list.neighbours());
        self.slideshow.loading();
        // Skipping quickly through files must not postpone "loading".
        if !self.waiting() {
            self.status = Status::Waiting(Instant::now() + PATIENCE);
        }
        self.refresh();
    }

    /// Takes the image away until there is another to show.
    fn blank(&mut self) {
        self.status = Status::Loading;
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.clear();
        }
        self.refresh();
    }

    pub fn waiting(&self) -> bool {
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
        let area = self.area();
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
                    view => {
                        let (fit, zoom) = (self.options.fit, self.options.zoom);
                        *view = Some(View::new(area, img, fit, zoom));
                    }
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
                self.player = Player::new(
                    &picture,
                    open,
                    self.options.animate,
                    self.options.frame_time,
                    Instant::now(),
                );
            }
            Err(e) => self.fail(e),
        }
        self.slideshow.shown(Instant::now());
        self.refresh();
    }

    fn fail(&mut self, error: String) {
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.clear();
        }
        self.player = None;
        let path = self.list.current().unwrap_or(Path::new(""));
        self.report(&format!("{}: {error}", path.display()));
        self.status = Status::Broken(error);
    }

    /// Shows the next frame of an animation, if it is time.
    fn animate(&mut self) {
        let (Some(gfx), Some(player), true) = (&mut self.gfx, &mut self.player, self.drawn) else {
            return;
        };
        let state = |p: &Player| (p.position(), p.playing(), p.broken);
        let before = state(player);
        let frame = player.tick(Instant::now());
        // The end of the file is news without a new frame.
        let changed = state(player) != before;
        if let (Some(picture), Some(path)) = (player.take_picture(), self.list.current()) {
            self.loader.keep(path, picture);
        }
        if let Some(frame) = frame {
            self.drawn = false;
            if let Err(e) = gfx.renderer.upload(&frame.image) {
                self.fail(e);
            }
        }
        if changed {
            self.refresh();
        }
    }

    /// The list has grown. Before that it had a file to show, or not.
    fn found(&mut self, started: bool) {
        if let Some(start) = self.options.start {
            if start >= self.list.len() {
                return;
            }
            self.list.start_at(start);
            self.options.start = None;
            self.moved = true;
        } else if !started {
            self.moved = self.list.current().is_some();
        } else if !self.waiting() {
            self.loader.want(None, self.list.neighbours());
            self.refresh();
        }
    }

    fn draw(&self) -> Result<(), Box<dyn Error>> {
        // On Wayland, drawing is what makes the window appear.
        if let (true, Some(gfx)) = (self.visible, &self.gfx) {
            let broken = matches!(self.status, Status::Broken(_));
            gfx.renderer
                .draw(gfx.size(), self.view.as_ref(), &self.look, broken);
            gfx.present()?;
        }
        Ok(())
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_none() {
            if event_loop.is_wayland() && self.options.geometry.place != [None; 2] {
                self.warn("Wayland does not let windows choose their place".into());
            }
            match Gfx::new(event_loop, &self.options) {
                Ok(gfx) => self.gfx = Some(gfx),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        let started = self.list.current().is_some();
        match event {
            Event::Found(Found::Warning(warning)) => self.warn(warning),
            Event::Found(Found::All(files)) => {
                self.list.replace(files);
                self.found(started);
            }
            Event::Found(Found::More(files)) => {
                self.list.append(files);
                self.found(started);
            }
            Event::Listed => {
                self.listed = true;
                if self.list.len() == 0 && !self.opened {
                    self.error = Some("no images found".into());
                }
                // There is no such number, so begin with the first.
                if self.options.start.take().is_some() {
                    self.found(false);
                }
            }
            Event::Font(font) => {
                self.text.found(font);
                self.shown.outdate();
                self.refresh();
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
                }
                self.resized();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.resized(),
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
        let now = Instant::now();
        if !self.moved && self.slideshow.tick(now) {
            if self.list.number() < self.list.len() {
                self.list.step(1);
            } else {
                self.list.go(0);
            }
            self.moved = self.list.len() > 1;
            self.slideshow.shown(now);
        }
        if self.notice.take_if(|n| n.1 <= now).is_some() {
            self.refresh();
        }
        // A file taken off the list may have been the last one.
        if self.listed && self.list.len() == 0 {
            return event_loop.exit();
        }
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
            if until > now {
                return event_loop.set_control_flow(ControlFlow::WaitUntil(until));
            }
            self.blank();
        }
        let player = self.player.as_ref().filter(|_| self.drawn);
        let due = [
            player.and_then(Player::deadline),
            self.slideshow.due,
            self.notice.as_ref().map(|n| n.1),
        ];
        let due = due.into_iter().flatten().min();
        event_loop.set_control_flow(due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
        // A bad file is shown once it is known to have company.
        if self.listed || !broken || self.list.len() > 1 {
            self.reveal();
        }
    }
}
