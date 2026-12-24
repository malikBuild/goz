mod decode;
mod render;
mod view;

use glutin::{
    config::ConfigTemplateBuilder,
    context::{
        ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext,
        PossiblyCurrentContext, Version,
    },
    display::{GetGlDisplay, GlDisplay},
    surface::{GlSurface, Surface, SwapInterval, WindowSurface},
};
use glutin_winit::{DisplayBuilder, GlWindow};
use image::RgbaImage;
use render::Renderer;
use std::{error::Error, num::NonZeroU32, path::PathBuf, process::ExitCode, thread};
use view::{Fit, View};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, NamedKey},
    platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11},
    raw_window_handle::HasWindowHandle,
    window::{Fullscreen, Window, WindowId},
};

type Decoded = Result<RgbaImage, String>;

struct Gfx {
    renderer: Renderer,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

struct App {
    path: PathBuf,
    gfx: Option<Gfx>,
    /// The image, if it arrives before the window exists.
    pending: Option<Decoded>,
    view: Option<View>,
    count: Option<u32>,
    ctrl: bool,
    dragging: bool,
    pointer: [f64; 2],
    error: Option<String>,
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: goz FILE");
        return ExitCode::from(1);
    };
    if args.next().is_some() {
        eprintln!("goz: only one file is supported for now");
        return ExitCode::from(2);
    }
    let mut app = App {
        path,
        gfx: None,
        pending: None,
        view: None,
        count: None,
        ctrl: false,
        dragging: false,
        pointer: [0.0; 2],
        error: None,
    };
    if let Err(e) = run(&mut app) {
        app.error = Some(e.to_string());
    }
    match app.error {
        Some(e) => {
            eprintln!("goz: {e}");
            ExitCode::FAILURE
        }
        None => ExitCode::SUCCESS,
    }
}

fn run(app: &mut App) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::<Decoded>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let path = app.path.clone();
    // Sending fails only if the window has already closed.
    thread::spawn(move || proxy.send_event(decode::decode(&path)));
    Ok(event_loop.run_app(app)?)
}

fn size_of(window: &Window) -> [f64; 2] {
    let size = window.inner_size();
    [size.width, size.height].map(|v| f64::from(v.max(1)))
}

impl Gfx {
    fn new(event_loop: &ActiveEventLoop) -> Result<Self, Box<dyn Error>> {
        // Hidden until there is something to show.
        let attributes = Window::default_attributes()
            .with_title("göz")
            .with_inner_size(LogicalSize::new(1024, 768))
            .with_visible(false);
        let attributes = WindowAttributesExtX11::with_name(attributes, "goz", "goz");
        let attributes = WindowAttributesExtWayland::with_name(attributes, "goz", "goz");
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, ConfigTemplateBuilder::new(), |mut configs| {
                configs.next().expect("no usable OpenGL configuration")
            })?;
        let window = window.ok_or("could not create a window")?;
        let handle = window.window_handle()?.as_raw();
        let display = config.display();
        // SAFETY: the window outlives the context and surface: `Gfx` drops its
        // fields in order, and `window` is last.
        let (surface, context, gl) = unsafe {
            let desktop = ContextAttributesBuilder::new()
                .with_profile(GlProfile::Core)
                .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
                .build(Some(handle));
            let embedded = ContextAttributesBuilder::new()
                .with_context_api(ContextApi::Gles(Some(Version::new(3, 0))))
                .build(Some(handle));
            let context = display
                .create_context(&config, &desktop)
                .or_else(|_| display.create_context(&config, &embedded))
                .map_err(|e| format!("OpenGL 3.3 or OpenGL ES 3.0 is required: {e}"))?;
            let attributes = window.build_surface_attributes(Default::default())?;
            let surface = display.create_window_surface(&config, &attributes)?;
            let context = context.make_current(&surface)?;
            let gl = glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s));
            (surface, context, gl)
        };
        // Without vsync goz still works, so ignore a refusal.
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        Ok(Gfx {
            renderer: Renderer::new(gl)?,
            surface,
            context,
            window,
        })
    }
}

impl App {
    fn show(&mut self, decoded: Decoded) -> Result<(), String> {
        let Some(gfx) = &mut self.gfx else {
            self.pending = Some(decoded);
            return Ok(());
        };
        let image = decoded.map_err(|e| format!("{}: {e}", self.path.display()))?;
        gfx.renderer.upload(&image)?;
        let img = [image.width(), image.height()].map(f64::from);
        self.view = Some(View::new(size_of(&gfx.window), img));
        gfx.window.set_visible(true);
        self.refresh();
        Ok(())
    }

    fn refresh(&self) {
        if let (Some(gfx), Some(view)) = (&self.gfx, &self.view) {
            let name = self.path.file_name().unwrap_or(self.path.as_os_str());
            gfx.window.set_title(&format!(
                "{} - {}x{} - {:.0}% - göz",
                name.to_string_lossy(),
                view.img[0],
                view.img[1],
                view.zoom * 100.0
            ));
            gfx.window.request_redraw();
        }
    }

    fn draw(&self) -> Result<(), Box<dyn Error>> {
        if let (Some(gfx), Some(view)) = (&self.gfx, &self.view) {
            gfx.renderer.draw(view);
            gfx.window.pre_present_notify();
            gfx.surface.swap_buffers(&gfx.context)?;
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
        // Modifier presses are keys too, and must not use up the count.
        if matches!(key, Key::Named(k) if !matches!(k, NamedKey::Escape
            | NamedKey::ArrowLeft | NamedKey::ArrowDown | NamedKey::ArrowUp | NamedKey::ArrowRight))
        {
            return;
        }
        let count = self.count.take().map(f64::from);
        let key = match key {
            Key::Named(NamedKey::ArrowLeft) => "h",
            Key::Named(NamedKey::ArrowDown) => "j",
            Key::Named(NamedKey::ArrowUp) => "k",
            Key::Named(NamedKey::ArrowRight) => "l",
            Key::Character(c) => c.as_str(),
            _ => return,
        };
        if key == "q" && !self.ctrl {
            return event_loop.exit();
        }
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
}

impl ApplicationHandler<Decoded> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let result = Gfx::new(event_loop).and_then(|gfx| {
            self.gfx = Some(gfx);
            match self.pending.take() {
                Some(decoded) => Ok(self.show(decoded)?),
                None => Ok(()),
            }
        });
        if let Err(e) = result {
            self.error = Some(e.to_string());
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, decoded: Decoded) {
        if let Err(e) = self.show(decoded) {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.draw() {
                    self.error = Some(e.to_string());
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(gfx) = &self.gfx {
                    gfx.window.resize_surface(&gfx.surface, &gfx.context);
                    if let Some(view) = &mut self.view {
                        view.resize(size_of(&gfx.window));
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
            } => self.dragging = state.is_pressed(),
            WindowEvent::CursorMoved { position, .. } => {
                let [x, y] = std::mem::replace(&mut self.pointer, position.into());
                if self.dragging
                    && let Some(view) = &mut self.view
                {
                    view.pan(position.x - x, position.y - y);
                    self.refresh();
                }
            }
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
}
