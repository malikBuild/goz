//! The window and its OpenGL context.

use crate::render::Renderer;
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
    dpi::LogicalSize,
    event_loop::ActiveEventLoop,
    platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11},
    raw_window_handle::HasWindowHandle,
    window::Window,
};

pub struct Gfx {
    pub renderer: Renderer,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    pub window: Window,
}

impl Gfx {
    pub fn new(event_loop: &ActiveEventLoop) -> Result<Self, Box<dyn Error>> {
        // Hidden until there is something to show, or loading takes a while.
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
