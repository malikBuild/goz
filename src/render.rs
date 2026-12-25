//! Draws one image as textured quads.

use crate::view::View;
use glow::HasContext;
use image::RgbaImage;

const TILE: u32 = 4096;
const BACKGROUND: [f32; 3] = [0.1; 3];
/// Shown in place of a file that cannot be opened.
const BROKEN: [f32; 3] = [0.25, 0.05, 0.05];

const VERTEX: &str = "
uniform vec4 rect; // x, y, width, height in clip space
uniform vec4 crop; // the same in texture space
out vec2 uv;
void main() {
    vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = crop.xy + corner * crop.zw;
    gl_Position = vec4(rect.xy + corner * rect.zw, 0.0, 1.0);
}";

const FRAGMENT: &str = "
uniform sampler2D image;
in vec2 uv;
out vec4 color;
void main() {
    vec4 pixel = texture(image, uv);
    vec2 cell = floor(gl_FragCoord.xy / 8.0);
    float checker = mod(cell.x + cell.y, 2.0) < 0.5 ? 0.4 : 0.6;
    color = vec4(pixel.rgb + checker * (1.0 - pixel.a), 1.0);
}";

struct Tile {
    texture: glow::Texture,
    /// Area of the image held by the texture: x, y, width, height. Includes a
    /// border from its neighbours, which hides seams.
    held: [u32; 4],
    /// Area of the image this tile draws.
    area: [u32; 4],
    /// The same area inside the texture, as fractions.
    crop: [f32; 4],
}

pub struct Renderer {
    gl: glow::Context,
    program: glow::Program,
    tiles: Vec<Tile>,
    size: (u32, u32),
}

/// Splits a length into (start, length) pieces of at most `max`.
fn pieces(len: u32, max: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..len)
        .step_by(max as usize)
        .map(move |start| (start, max.min(len - start)))
}

impl Renderer {
    pub fn new(gl: glow::Context) -> Result<Self, String> {
        let header = if gl.version().is_embedded {
            "#version 300 es\nprecision highp float;"
        } else {
            "#version 330 core"
        };
        // SAFETY: the caller made this context current, and it stays so.
        unsafe {
            let program = gl.create_program()?;
            for (kind, source) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, FRAGMENT),
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, &format!("{header}{source}"));
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    return Err(gl.get_shader_info_log(shader));
                }
                gl.attach_shader(program, shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            gl.use_program(Some(program));
            gl.bind_vertex_array(Some(gl.create_vertex_array()?));
            Ok(Renderer {
                gl,
                program,
                tiles: Vec::new(),
                size: (0, 0),
            })
        }
    }

    pub fn clear(&mut self) {
        for tile in self.tiles.drain(..) {
            // SAFETY: the context is current and owns the texture.
            unsafe { self.gl.delete_texture(tile.texture) };
        }
    }

    /// Replaces the image. One of the same size reuses the textures.
    pub fn upload(&mut self, image: &RgbaImage) -> Result<(), String> {
        if self.tiles.is_empty() || self.size != image.dimensions() {
            self.clear();
            self.allocate(image.dimensions())?;
        }
        let gl = &self.gl;
        // SAFETY: the context is current. Every upload reads the `held`
        // rectangle, which lies inside `image`.
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, image.width() as i32);
            for tile in &self.tiles {
                let [x, y, w, h] = tile.held.map(|v| v as i32);
                gl.bind_texture(glow::TEXTURE_2D, Some(tile.texture));
                gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, x);
                gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, y);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    w,
                    h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(image.as_raw())),
                );
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
        }
        self.check()
    }

    fn allocate(&mut self, (w, h): (u32, u32)) -> Result<(), String> {
        let gl = &self.gl;
        // SAFETY: the context is current.
        unsafe {
            let max = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) as u32;
            let (tile, border) = if w.max(h) <= max {
                (max, 0)
            } else {
                (TILE.min(max) - 2, 1)
            };
            for (y, th) in pieces(h, tile) {
                for (x, tw) in pieces(w, tile) {
                    let (tx, ty) = (x.saturating_sub(border), y.saturating_sub(border));
                    let held = [
                        tx,
                        ty,
                        (x + tw + border).min(w) - tx,
                        (y + th + border).min(h) - ty,
                    ];
                    let [fw, fh] = [held[2] as f32, held[3] as f32];
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    for (name, value) in [
                        (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
                        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    ] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
                    }
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA8 as i32,
                        held[2] as i32,
                        held[3] as i32,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None),
                    );
                    self.tiles.push(Tile {
                        texture,
                        held,
                        area: [x, y, tw, th],
                        crop: [
                            (x - tx) as f32 / fw,
                            (y - ty) as f32 / fh,
                            tw as f32 / fw,
                            th as f32 / fh,
                        ],
                    });
                }
            }
        }
        self.size = (w, h);
        self.check()
    }

    fn check(&self) -> Result<(), String> {
        // SAFETY: the context is current.
        match unsafe { self.gl.get_error() } {
            glow::NO_ERROR => Ok(()),
            e => Err(format!("the GPU refused the image (OpenGL error {e:#x})")),
        }
    }

    pub fn draw(&self, view: Option<&View>, broken: bool) {
        let gl = &self.gl;
        let [r, g, b] = if broken { BROKEN } else { BACKGROUND };
        // SAFETY: the context is current.
        unsafe {
            gl.clear_color(r, g, b, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        let Some(view) = view else { return };
        let [w, h] = view.win;
        // Whole pixels keep a 100% image sharp.
        let [px, py] = view.pos.map(f64::round);
        // SAFETY: the context is current and owns every object used here.
        unsafe {
            let rect = gl.get_uniform_location(self.program, "rect");
            let crop = gl.get_uniform_location(self.program, "crop");
            gl.viewport(0, 0, w as i32, h as i32);
            for tile in &self.tiles {
                let [x, y, tw, th] = tile.area.map(|v| f64::from(v) * view.zoom);
                let (x, y) = (px + x, py + y);
                // Very long, thin images would otherwise fall between pixels.
                let (tw, th) = (tw.max(1.0), th.max(1.0));
                if x >= w || y >= h || x + tw <= 0.0 || y + th <= 0.0 {
                    continue;
                }
                gl.bind_texture(glow::TEXTURE_2D, Some(tile.texture));
                gl.uniform_4_f32(
                    rect.as_ref(),
                    (x / w * 2.0 - 1.0) as f32,
                    (1.0 - y / h * 2.0) as f32,
                    (tw / w * 2.0) as f32,
                    (-th / h * 2.0) as f32,
                );
                gl.uniform_4_f32_slice(crop.as_ref(), &tile.crop);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
    }
}
