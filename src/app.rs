//! The state of the viewer, and how it reacts to events.

use crate::{
    args::Options,
    bar::{BROKEN, badge},
    decode::{About, decode},
    grid::Grid,
    keys::Press,
    list::{List, lines},
    loader::{Loaded, Loader, Outcome},
    overlay::Panel,
    platform,
    player::{Player, Stream},
    render::Look,
    scan::{Found, is_dir, scan},
    script::Scripts,
    slideshow::Slideshow,
    status::{Shown, report},
    text::{Text, find_font},
    thumbmode::signs,
    thumbs::{Thumbs, cache_dir, clean_cache},
    view::View,
    watch::{PAUSE, Watch, stamp},
    window::Gfx,
};
use ab_glyph::FontVec;
use std::{
    cell::RefCell,
    collections::HashSet,
    error::Error,
    io::{Write, stdin, stdout},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::WindowId,
};

/// How long the previous image stays before "loading" is shown.
const PATIENCE: Duration = Duration::from_millis(150);
/// How often to ask whether a minimized window is back.
const RECHECK: Duration = Duration::from_millis(250);

pub enum Event {
    /// The flag tells that another scan has taken over.
    Found(Found, Arc<AtomicBool>),
    /// The list is complete. The flag is the same.
    Listed(Arc<AtomicBool>),
    Font(Option<FontVec>),
    Loaded(Loaded),
    /// An animation has more frames ready.
    Decoded,
    /// What an info script said, or why it failed. The flag tells that nobody
    /// wants to know any more.
    #[cfg(unix)]
    Said(usize, Result<String, String>, Arc<AtomicBool>),
    /// The files that key-handler changed or deleted, and why it failed.
    #[cfg(unix)]
    Handled(Vec<PathBuf>, Option<String>),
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
    pub proxy: EventLoopProxy<Event>,
    pub list: List,
    pub loader: Loader,
    /// Results with a lower id predate a reload.
    pub oldest: u64,
    pub status: Status,
    /// The current file or the grid changed. That is acted on once per batch of
    /// events, so that held keys do not queue up behind slow uploads.
    pub moved: bool,
    /// The list is complete.
    pub listed: bool,
    /// Ends the scan under way.
    stop: Arc<AtomicBool>,
    /// The user asked for that scan.
    asked: bool,
    pub opened: bool,
    pub gfx: Option<Gfx>,
    visible: bool,
    pub view: Option<View>,
    /// The size of the image that the view was made for.
    fitted: (u32, u32),
    pub look: Look,
    pub text: Text,
    pub show_bar: bool,
    pub shown: Shown,
    pub notice: Option<(String, Instant)>,
    pub slideshow: Slideshow,
    pub player: Option<Player>,
    /// The last frame reached the screen. Without that, as in a hidden window,
    /// an animation waits.
    drawn: bool,
    /// When to ask again; `None` if the window is not minimized.
    minimized: Option<Instant>,
    pub count: Option<u32>,
    /// Control, Alt and Shift.
    pub mods: [bool; 3],
    pub press: Option<Press>,
    pub pointer: [f64; 2],
    /// Thumbnails are shown, not the image.
    pub in_grid: bool,
    pub grid: Grid,
    /// What files get while the right button is held.
    pub marking: Option<bool>,
    /// The file clicked last, and when.
    pub clicked: Option<(usize, Instant)>,
    /// Part of a row left over from scrolling.
    pub wheel: f64,
    /// Print the current file if none is marked.
    pub pick: bool,
    pub quit: bool,
    pub panel: Panel,
    pub scripts: Scripts,
    /// What is known of the image on screen.
    pub about: About,
    pub watch: Watch,
    /// When to look at the file again.
    look_at: Instant,
    /// The file on screen is being read again.
    again: bool,
    error: Option<String>,
}

/// Makes the thumbnails of all files, without a window.
fn update_cache(o: &Options, thumbs: &Thumbs) -> Result<ExitCode, Box<dyn Error>> {
    let files = RefCell::new(Vec::new());
    scan(o, stdin(), &AtomicBool::new(false), &|found| match found {
        Found::All(mut more) | Found::More(mut more) => files.borrow_mut().append(&mut more),
        Found::Warning(warning) => report(o, &warning),
    });
    let files = files.into_inner();
    if files.is_empty() {
        return Err("no images found".into());
    }
    let any = thumbs.update(&files, |problem| report(o, &problem));
    Ok(u8::from(!any).into())
}

pub fn run(options: Options) -> Result<ExitCode, Box<dyn Error>> {
    if options.clean_cache {
        clean_cache()?;
        if !options.update_cache {
            return Ok(ExitCode::SUCCESS);
        }
    }
    let dir = cache_dir().filter(|_| !options.private);
    let thumbs = Thumbs::new(dir, &options)?;
    if options.update_cache {
        return update_cache(&options, &thumbs);
    }
    let mut builder = EventLoop::<Event>::with_user_event();
    if options.embed.is_some() && !platform::use_x11(&mut builder) {
        report(&options, "-e needs X11");
        return Ok(ExitCode::from(2));
    }
    let event_loop = builder.build().map_err(|e| {
        // It begins with a place in the source of winit.
        let text = e.to_string();
        format!("no display: {}", text.split(": ").last().unwrap_or(&text))
    })?;
    let proxy = event_loop.create_proxy();
    let thumbs = Arc::new(thumbs);
    let loader = Loader::new(
        move |(path, side), runner| match side {
            0 => {
                // Taken before decoding, so that a later change is noticed.
                let stamp = stamp(path);
                let mut picture = decode(path, runner)?;
                picture.about.stamp = stamp;
                Ok(picture)
            }
            _ => thumbs.get(path, *side, runner).map(|(p, _)| p),
        },
        move |loaded| proxy.send_event(Event::Loaded(loaded)).is_ok(),
    );

    let proxy = event_loop.create_proxy();
    let font = options.font.as_ref().and_then(|name| find_font(name, 'a'));
    let text = Text::new(options.style, font, move |c| {
        let proxy = proxy.clone();
        thread::spawn(move || proxy.send_event(Event::Font(find_font("sans-serif", c))));
    });

    let mut app = App::new(&options, event_loop.create_proxy(), loader, text);
    for problem in &options.problems {
        app.warn(problem.clone());
    }
    if !app.in_grid {
        app.status = Status::Waiting(Instant::now() + PATIENCE);
        app.load();
    }
    app.scan();
    // Files that were named are listed as they are.
    let alone = options.siblings && options.files.len() == 1;
    app.options.recursive &= !options.stdin && (alone || app.only_folders());
    event_loop.run_app(&mut app)?;
    app.stop.store(true, Relaxed);
    // The window must not stay, frozen, for as long as the rest takes. X11
    // closes it at the very end only, so hide it.
    if let Some(gfx) = app.gfx.take() {
        gfx.window.set_visible(false);
    }
    if app.options.stdout {
        let paths = lines(&app.list.marked(app.pick), app.options.end());
        let mut stdout = stdout();
        let written = stdout.write_all(&paths).and_then(|()| stdout.flush());
        written.map_err(|e| format!("stdout: {e}"))?;
    }
    if let Some(unwritten) = app.scripts.unwritten {
        // Half a list could make key-handler act on the wrong files.
        let _ = unwritten.recv();
    }
    match (app.error, app.status) {
        (Some(e), _) => Err(e.into()),
        // Already reported, but nothing could be opened.
        (_, Status::Broken(_)) if !app.opened => Ok(ExitCode::FAILURE),
        _ => Ok(ExitCode::SUCCESS),
    }
}

impl App {
    /// The state at the start, with the first file listed if it is known.
    fn new(options: &Options, proxy: EventLoopProxy<Event>, loader: Loader, text: Text) -> Self {
        let mut grid = Grid::default();
        grid.level = options.level;
        grid.arrange([1.0; 2], 1.0, 0, 0);

        // The first file need not wait for the scan.
        let first = options.files.first().filter(|f| !is_dir(f, options));
        let first = first.filter(|_| !options.stdin && options.start.is_none());
        App {
            proxy,
            list: List::new(first.cloned().into_iter().collect()),
            loader,
            oldest: 0,
            status: Status::Loading,
            moved: true,
            listed: false,
            stop: Arc::default(),
            asked: false,
            opened: false,
            gfx: None,
            visible: false,
            view: None,
            fitted: (0, 0),
            look: Look {
                anti_alias: options.anti_alias,
                checkerboard: options.checkerboard,
                tone: [options.gamma, 0, 0],
            },
            text,
            show_bar: options.bar,
            shown: Shown::default(),
            notice: None,
            slideshow: Slideshow::new(
                options.slideshow.is_some(),
                options.slideshow.unwrap_or(options.delay),
            ),
            player: None,
            drawn: true,
            minimized: None,
            count: None,
            mods: [false; 3],
            press: None,
            pointer: [0.0; 2],
            in_grid: options.thumbnails,
            grid,
            marking: None,
            clicked: None,
            wheel: 0.0,
            pick: false,
            quit: false,
            panel: Panel::default(),
            scripts: Scripts::default(),
            about: About::default(),
            watch: Watch::default(),
            look_at: Instant::now(),
            again: false,
            error: None,
            options: options.clone(),
        }
    }

    /// Shows the current file, now if it is in memory and otherwise when decoded.
    fn load(&mut self) {
        let Some(path) = self.list.current().map(Path::to_path_buf) else {
            if !self.waiting() {
                self.blank();
            }
            return;
        };
        self.list.view();
        if let Some(outcome) = self.loader.get(&path, 0) {
            return self.show(outcome);
        }
        self.preload(false);
        self.slideshow.loading();
        match self.status {
            Status::Loading => return self.blank(),
            // Skipping quickly through files must not postpone "loading".
            Status::Waiting(_) => {}
            _ => self.status = Status::Waiting(Instant::now() + PATIENCE),
        }
        self.refresh();
    }

    /// Forgets what is known of files that changed, and shows them anew.
    pub fn reload(&mut self, files: Vec<PathBuf>) {
        let (files, gone): (HashSet<_>, HashSet<_>) =
            files.into_iter().partition(|file| file.exists());
        if files.is_empty() && gone.is_empty() {
            return;
        }
        let current = self.list.current().map(Path::to_path_buf);
        self.list.forget(&gone);
        self.moved |= self.list.current() != current.as_deref();
        self.oldest = self.loader.forget(|key| files.contains(&key.0));
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.thumbs.retain(|path, _| !files.contains(path));
        }
        self.moved |= self.in_grid || self.waiting();
        if !self.moved {
            // The old image stays until the new one is ready.
            self.again |= self.list.current().is_some_and(|path| files.contains(path));
            self.preload(!self.again);
        }
    }

    /// Looks whether another program has changed the current file.
    fn look(&mut self) {
        let Some(path) = self.list.current().map(Path::to_path_buf) else {
            return;
        };
        let stamp = stamp(&path);
        if self.watch.changed(stamp) {
            match stamp {
                Some(_) => self.reload(vec![path]),
                None => self.warn(format!("{}: file is gone", path.display())),
            }
        }
    }

    /// Has the current file loaded, unless it is `shown`, and those around it.
    fn preload(&self, shown: bool) {
        let current = self.list.current().map(|path| (path.into(), 0));
        let near = self.list.neighbours().into_iter().map(|path| (path, 0));
        self.loader.want(current, shown, near.collect());
    }

    /// Takes the image away until there is another to show. A thumbnail, if
    /// there is one in memory, fills in for it.
    fn blank(&mut self) {
        self.status = Status::Loading;
        let thumb = self.list.current().and_then(|path| self.thumb(path));
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.clear();
            if let Some(Ok(thumb)) = thumb
                && gfx.renderer.upload(&thumb.frame.image).is_ok()
            {
                self.fit(thumb.size);
            }
        }
        self.refresh();
    }

    /// Places an image of this size in the window.
    fn fit(&mut self, (w, h): (u32, u32)) {
        self.fitted = (w, h);
        let img = [w, h].map(f64::from);
        match &mut self.view {
            Some(view) => view.set_image(img),
            None => {
                let (fit, zoom) = (self.options.fit, self.options.zoom);
                self.view = Some(View::new(self.area(), img, fit, zoom));
            }
        }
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
        self.preload(true);
        if self.gfx.is_none() {
            return;
        }
        self.moved = false;
        let again = std::mem::take(&mut self.again);
        // It may still be half written. Then the old image is better.
        let problem = match &outcome {
            Err(e) => Some(e.as_str()),
            Ok(picture) => picture.incomplete.then_some("incomplete"),
        };
        if let (true, Some(problem), Status::Ready { incomplete: false }) =
            (again, problem, &self.status)
        {
            return self.warn(format!("the changed file cannot be shown: {problem}"));
        }
        self.scripts.shows += 1;
        let Some(gfx) = &mut self.gfx else { return };
        let result = outcome.and_then(|picture| {
            gfx.renderer.upload(&picture.frame.image)?;
            Ok(picture)
        });
        match result {
            Ok(picture) => {
                // Zoom and place stay if the size does.
                if !again || self.fitted != picture.size {
                    self.fit(picture.size);
                }
                self.about = picture.about.clone();
                self.watch.read = self.about.stamp;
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
            Err(e) => {
                self.watch.read = self.list.current().and_then(stamp);
                self.fail(e);
            }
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
        report(&self.options, &format!("{}: {error}", path.display()));
        self.status = Status::Broken(error);
    }

    /// Shows the next frame of an animation, if it is time.
    fn animate(&mut self) {
        let ready = self.drawn && !self.in_grid;
        let (Some(gfx), Some(player), true) = (&mut self.gfx, &mut self.player, ready) else {
            return;
        };
        let state = |p: &Player| (p.position(), p.playing(), p.broken);
        let before = state(player);
        let moved = player.tick(Instant::now());
        // The end of the file is news without a new frame.
        let changed = state(player) != before;
        let changes = std::mem::take(&mut player.changes);
        // Without the bar, a frame like the one before needs no drawing.
        let same = player.playing() && changes.iter().all(|patch| patch.places.is_empty());
        let patched = changes.iter().try_for_each(|p| gfx.renderer.patch(p));
        if let Err(e) = patched {
            self.fail(e);
        } else if !changed || same && !self.show_bar {
            return;
        }
        self.drawn = !moved;
        self.refresh();
    }

    /// Looks for files in the background, in place of a scan under way.
    fn scan(&mut self) {
        self.stop.store(true, Relaxed);
        self.stop = Arc::default();
        self.listed = false;
        let (o, stop, proxy) = (self.options.clone(), self.stop.clone(), self.proxy.clone());
        thread::spawn(move || {
            // Sending fails only if the window has already closed.
            let send = |event| drop(proxy.send_event(event));
            scan(&o, stdin(), &stop, &|found| {
                send(Event::Found(found, stop.clone()));
            });
            send(Event::Listed(stop));
        });
    }

    fn only_folders(&self) -> bool {
        let o = &self.options;
        o.files.iter().all(|path| is_dir(path, o))
    }

    /// Takes in the subfolders, or goes back to the folder of the current file.
    pub fn toggle_recursive(&mut self) {
        let folders = self.only_folders();
        let o = &mut self.options;
        if o.stdin || o.files.len() > 1 && !folders {
            return self.warn("subfolders need one file or only folders".into());
        }
        o.recursive ^= true;
        if let Some(path) = self.list.current()
            && !(o.recursive && folders)
        {
            (o.files, o.siblings) = (vec![path.into()], true);
        }
        self.asked = true;
        self.scan();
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
        } else if self.in_grid {
            self.status = Status::Loading;
            self.moved = true;
        } else if !started {
            self.moved = self.list.current().is_some();
        } else if !self.waiting() {
            self.preload(true);
            self.refresh();
        }
    }

    /// X11 goes on drawing a minimized window, and need not ask for a redraw
    /// when it returns.
    fn check_minimized(&mut self) {
        let gfx = self.gfx.as_ref();
        let minimized = gfx.and_then(|gfx| gfx.window.is_minimized()) == Some(true);
        self.drawn = !minimized;
        self.minimized = minimized.then(|| Instant::now() + RECHECK);
    }

    fn draw(&mut self) -> Result<(), Box<dyn Error>> {
        // On Wayland, drawing is what makes the window appear.
        if let (true, Some(gfx)) = (self.visible, &self.gfx) {
            let ground = match self.status {
                Status::Broken(_) => BROKEN,
                _ => self.options.style.background,
            };
            let view = self.view.as_ref().filter(|_| !self.in_grid);
            let cells = self.cells();
            gfx.renderer
                .draw(gfx.size(), view, &cells, &self.look, ground);
            gfx.present()?;
            self.panel.drawn(Instant::now());
        }
        Ok(())
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_none() {
            if platform::is_wayland(event_loop) && self.options.geometry.place != [None; 2] {
                self.warn("Wayland does not let windows choose their place".into());
            }
            match Gfx::new(event_loop, &self.options) {
                Ok(mut gfx) => {
                    let signs = signs(&self.options.style);
                    let signs = signs.map(|(sign, color)| badge(&mut self.text, sign, color));
                    let signs = signs.iter().map(|image| gfx.renderer.small(image));
                    gfx.renderer.signs = signs.filter_map(Result::ok).collect();
                    self.gfx = Some(gfx);
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        let started = self.list.current().is_some();
        match event {
            Event::Found(_, stop) | Event::Listed(stop) if stop.load(Relaxed) => {}
            Event::Found(Found::Warning(warning), _) => self.warn(warning),
            Event::Found(Found::All(files), _) => {
                self.list.restart();
                self.list.append(files);
                self.found(started);
            }
            Event::Found(Found::More(files), _) => {
                self.list.append(files);
                self.found(started);
            }
            Event::Listed(_) => {
                self.listed = true;
                if self.list.len() == 0 && !self.opened {
                    self.error = Some("no images found".into());
                }
                // There is no such number, so begin with the first.
                if self.options.start.take().is_some() {
                    self.found(false);
                }
                if std::mem::take(&mut self.asked) {
                    match self.list.strays() {
                        0 if !self.options.recursive || self.list.spread() => {}
                        0 => self.warn("no images in subfolders".into()),
                        n => self.warn(format!("marked files kept from elsewhere: {n}")),
                    }
                }
                if self.opened {
                    self.refresh();
                }
            }
            Event::Font(font) => {
                self.text.found(font);
                self.shown.outdate();
                self.refresh();
            }
            // The next frame is taken before going to sleep.
            Event::Decoded => {}
            #[cfg(unix)]
            Event::Said(which, said, cancel) => self.said(which, said, &cancel),
            #[cfg(unix)]
            Event::Handled(files, problem) => {
                self.scripts.unwritten = None;
                self.reload(files);
                match problem {
                    Some(problem) => self.warn(format!("key-handler: {problem}")),
                    None => self.refresh(),
                }
            }
            Event::Loaded(l) if self.in_grid => {
                self.show_thumb(&l.key.0);
                match l.outcome {
                    Ok(_) => self.opened = true,
                    // This may be a reason to stop.
                    Err(e) if self.list.len() == 1 => self.fail(e),
                    Err(_) => {}
                }
            }
            Event::Loaded(l) => {
                let current = l.key.1 == 0 && self.list.current() == Some(&l.key.0);
                if (self.waiting() || self.again) && l.id >= self.oldest && current {
                    self.show(l.outcome);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                self.check_minimized();
                if let Err(e) = self.draw() {
                    self.error = Some(e.to_string());
                }
            }
            // Windows takes the size away from a minimized window.
            WindowEvent::Resized(size) if size.width > 0 => {
                if let Some(gfx) = &self.gfx {
                    gfx.resized();
                }
                self.resized();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.resized(),
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.mods = [m.control_key(), m.alt_key(), m.shift_key()];
            }
            WindowEvent::KeyboardInput {
                event,
                // Keys that were down before the window had the focus.
                is_synthetic: false,
                ..
            } if event.state.is_pressed() => self.key(&event),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => self.pressed(button),
            WindowEvent::MouseInput { button, .. } => self.released(button),
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position.into()),
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    // Touchpads report pixels.
                    MouseScrollDelta::PixelDelta(p) => p.y / 50.0,
                };
                self.wheel(steps);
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
        if self.panel.rests(now) {
            self.refresh();
        }
        // A file taken off the list may have been the last one.
        if self.quit || self.listed && self.list.len() == 0 {
            return event_loop.exit();
        }
        if std::mem::take(&mut self.moved) {
            if self.in_grid {
                self.arrange();
            } else {
                self.player = None;
                self.again = false;
                self.load();
            }
        }
        if self.minimized.is_some_and(|time| time <= now) {
            self.check_minimized();
        }
        if self.look_at <= now {
            self.look_at = now + PAUSE;
            if !self.moved && !self.in_grid && !self.waiting() {
                self.look();
            }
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
        let player = self.player.as_ref().filter(|_| self.drawn && !self.in_grid);
        let due = [
            player.and_then(Player::deadline),
            self.slideshow.due,
            self.notice.as_ref().map(|n| n.1),
            self.minimized.filter(|_| self.player.is_some()),
            self.panel.due(),
            (!self.in_grid).then_some(self.look_at),
        ];
        let due = due.into_iter().flatten().min();
        event_loop.set_control_flow(due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
        // A bad file is shown once it is known to have company.
        if self.listed || !broken || self.list.len() > 1 {
            self.reveal();
        }
    }
}
