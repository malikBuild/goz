//! The window and its OpenGL context.

use crate::{
    args::{Geometry, Offset, Options},
    render::Renderer,
};
use glow::HasContext;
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
use std::{error::Error, num::NonZeroU32};
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event_loop::ActiveEventLoop,
    platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11},
    raw_window_handle::HasWindowHandle,
    window::{Fullscreen, Window, WindowAttributes},
};

pub struct Gfx {
    pub renderer: Renderer,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    pub window: Window,
}

fn place(
    attributes: WindowAttributes,
    event_loop: &ActiveEventLoop,
    geometry: &Geometry,
) -> WindowAttributes {
    let [w, h] = geometry.size;
    let Some(monitor) = event_loop.primary_monitor() else {
        // Wayland: it neither tells the screen nor takes a place.
        let size = [w.unwrap_or(1024), h.unwrap_or(768)];
        return attributes.with_inner_size(LogicalSize::<u32>::from(size));
    };
    let PhysicalSize { width, height } = monitor.size();
    let size = |given: Option<u32>, usual: f64, screen: u32| {
        // Leave room for a title bar and panels.
        given.unwrap_or((screen / 10 * 9).min((usual * monitor.scale_factor()) as u32))
    };
    let size = [size(w, 1024.0, width), size(h, 768.0, height)];
    let attributes = attributes.with_inner_size(PhysicalSize::<u32>::from(size));
    if geometry.place == [None, None] {
        return attributes;
    }
    let at = |i: usize, screen: u32| match geometry.place[i] {
        Some(Offset::Start(v)) => v,
        Some(Offset::End(v)) => (screen as i32 - size[i] as i32).saturating_sub(v),
        None => 0,
    };
    attributes.with_position(PhysicalPosition::new(at(0, width), at(1, height)))
}

impl Gfx {
    pub fn new(event_loop: &ActiveEventLoop, o: &Options) -> Result<Self, Box<dyn Error>> {
        // Hidden until there is something to show, or loading takes a while.
        let attributes = Window::default_attributes()
            .with_title("göz")
            .with_visible(false)
            .with_fullscreen(o.fullscreen.then_some(Fullscreen::Borderless(None)));
        let attributes = place(attributes, event_loop, &o.geometry);
        let attributes = match o.embed {
            Some(id) => attributes.with_embed_parent_window(id),
            None => attributes,
        };
        let attributes = WindowAttributesExtX11::with_name(attributes, "goz", &o.name);
        let attributes = WindowAttributesExtWayland::with_name(attributes, &o.name, "goz");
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
        // SAFETY: the context is current.
        let name = unsafe { gl.get_parameter_string(glow::RENDERER) }.to_lowercase();
        // Software cannot wait for the screen. On X11, Mesa 18 passes the wish on
        // to the server, whose late error would then make winit panic.
        let software = ["llvmpipe", "softpipe", "software"];
        if !software.iter().any(|kind| name.contains(kind)) {
            // Without vsync goz still works, so ignore a refusal.
            let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        }
        Ok(Gfx {
            renderer: Renderer::new(gl)?,
            surface,
            context,
            window,
        })
    }

    pub fn size(&self) -> [f64; 2] {
        let size = self.window.inner_size();
        [size.width, size.height].map(|v| f64::from(v.max(1)))
    }

    pub fn resized(&self) {
        self.window.resize_surface(&self.surface, &self.context);
    }

    pub fn present(&self) -> Result<(), glutin::error::Error> {
        self.window.pre_present_notify();
        self.surface.swap_buffers(&self.context)
    }
}
