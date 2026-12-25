//! Draws one image as textured quads.

use crate::{
    bar::BROKEN,
    player::Patch,
    view::{Turn, UPRIGHT, View},
};
use glow::HasContext;
use image::RgbaImage;
use std::{cell::Cell, collections::HashMap, path::PathBuf, rc::Rc};

const TILE: u32 = 4096;
pub const BACKGROUND: [u8; 3] = [26; 3];

const VERTEX: &str = "
uniform vec4 rect; // x, y, width, height in clip space
uniform vec4 crop; // the same in texture space
uniform mat2 turn; // from offsets on screen to offsets in the texture
out vec2 uv;
void main() {
    vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = crop.xy + ((corner - 0.5) * turn + 0.5) * crop.zw;
    gl_Position = vec4(rect.xy + corner * rect.zw, 0.0, 1.0);
}";

const FRAGMENT: &str = "
uniform sampler2D image;
uniform vec3 tone; // gamma, brightness, contrast
uniform vec4 ground; // background, and whether to use a checkerboard instead
in vec2 uv;
out vec4 color;
void main() {
    vec4 pixel = texture(image, uv);
    // Tones apply to straight alpha.
    vec3 rgb = pow(pixel.rgb / max(pixel.a, 0.001), vec3(1.0 / tone.x));
    rgb = clamp((rgb - 0.5) * tone.z + 0.5 + tone.y, 0.0, 1.0);
    vec2 cell = floor(gl_FragCoord.xy / 8.0);
    float checker = mod(cell.x + cell.y, 2.0) < 0.5 ? 0.4 : 0.6;
    vec3 behind = mix(ground.rgb, vec3(checker), ground.a);
    color = vec4(mix(behind, rgb, pixel.a), 1.0);
}";

/// Freed when dropped, which must be while the context is current.
pub struct Texture {
    gl: Rc<glow::Context>,
    id: glow::Texture,
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: the context is current and owns the texture.
        unsafe { self.gl.delete_texture(self.id) };
    }
}

struct Tile {
    texture: Texture,
    /// Area of the image held by the texture: x, y, width, height. Includes a
    /// border from its neighbours, which hides seams.
    held: [u32; 4],
    /// Area of the image this tile draws.
    area: [u32; 4],
    /// The same area inside the texture, as fractions.
    crop: [f32; 4],
    /// The mipmaps, which only shrinking needs, are up to date.
    mipmaps: Cell<bool>,
}

/// How to show the image, whatever its size and place.
pub struct Look {
    pub anti_alias: bool,
    pub checkerboard: bool,
    /// Gamma, brightness and contrast, each from -32 to 32.
    pub tone: [i32; 3],
}

impl Look {
    /// The same ranges as nsxiv: gamma up to 10, contrast up to 4.
    fn tone(&self) -> [f32; 3] {
        let [gamma, brightness, contrast] = self.tone.map(|v| v as f32 / 32.0);
        let factor = |v: f32, most: f32| 1.0 + v * if v < 0.0 { 1.0 } else { most - 1.0 };
        // At zero gamma everything would be black; avoid dividing by it.
        [
            factor(gamma, 10.0).max(0.001),
            brightness,
            factor(contrast, 4.0),
        ]
    }
}

/// An image drawn over everything, pixel for pixel.
type Overlay = Option<(Texture, [f64; 2])>;

/// The size is that of the whole image. `None` for one that cannot be shown.
pub type Thumb = Option<(Texture, (u32, u32))>;

/// Fills a rectangle: x, y, width, height.
pub type Shape<'a> = ([f64; 4], &'a Texture);

pub struct Renderer {
    gl: Rc<glow::Context>,
    program: glow::Program,
    tiles: Vec<Tile>,
    size: (u32, u32),
    bar: Overlay,
    message: Overlay,
    /// What the grid has on screen.
    pub thumbs: HashMap<PathBuf, Thumb>,
    /// See `thumbmode::SIGNS`.
    pub signs: Vec<Texture>,
}

/// Splits a length into (start, length) pieces of at most `max`.
pub fn pieces(len: u32, max: u32) -> impl Iterator<Item = (u32, u32)> {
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
                gl: Rc::new(gl),
                program,
                tiles: Vec::new(),
                size: (0, 0),
                bar: None,
                message: None,
                thumbs: HashMap::new(),
                signs: Vec::new(),
            })
        }
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    /// Replaces the image. One of the same size reuses the textures.
    pub fn upload(&mut self, image: &RgbaImage) -> Result<(), String> {
        if self.tiles.is_empty() || self.size != image.dimensions() {
            self.clear();
            self.allocate(image.dimensions())?;
        }
        self.write([0, 0, image.width(), image.height()], image.as_raw());
        self.check()
    }

    /// Changes parts of the image.
    pub fn patch(&self, patch: &Patch) -> Result<(), String> {
        let mut pixels = &patch.pixels[..];
        for &place in &patch.places {
            let (part, rest) = pixels.split_at(place[2] as usize * place[3] as usize * 4);
            self.write(place, part);
            pixels = rest;
        }
        self.check()
    }

    /// Replaces the pixels in a rectangle: x, y, width, height.
    fn write(&self, [x, y, w, h]: [u32; 4], pixels: &[u8]) {
        assert!(pixels.len() >= w as usize * h as usize * 4);
        let gl = &self.gl;
        for tile in &self.tiles {
            let [tx, ty, tw, th] = tile.held;
            let (left, top) = (x.max(tx), y.max(ty));
            let (right, bottom) = ((x + w).min(tx + tw), (y + h).min(ty + th));
            if left >= right || top >= bottom {
                continue;
            }
            // SAFETY: the context is current. This reads the part of the
            // rectangle that the tile holds, and `pixels` has all of it.
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(tile.texture.id));
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, w as i32);
                gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, (left - x) as i32);
                gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, (top - y) as i32);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    (left - tx) as i32,
                    (top - ty) as i32,
                    (right - left) as i32,
                    (bottom - top) as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
            }
            tile.mipmaps.set(false);
        }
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
                    let texture = self.texture(held[2], held[3], None)?;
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
                        mipmaps: Cell::new(false),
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

    fn texture(&self, w: u32, h: u32, pixels: Option<&[u8]>) -> Result<Texture, String> {
        let gl = &self.gl;
        // SAFETY: the context is current. `pixels` is a whole RGBA image.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for name in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, glow::CLAMP_TO_EDGE as i32);
            }
            for name in [
                glow::UNPACK_ROW_LENGTH,
                glow::UNPACK_SKIP_PIXELS,
                glow::UNPACK_SKIP_ROWS,
            ] {
                gl.pixel_store_i32(name, 0);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w as i32,
                h as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(pixels),
            );
            let gl = gl.clone();
            Ok(Texture { gl, id: texture })
        }
    }

    /// Holds an image to be drawn small.
    pub fn small(&self, image: &RgbaImage) -> Result<Texture, String> {
        let texture = self.texture(image.width(), image.height(), Some(image.as_raw()))?;
        // SAFETY: the context is current, and the new texture is bound.
        unsafe { self.gl.generate_mipmap(glow::TEXTURE_2D) };
        Ok(texture)
    }

    /// Shows an image along the bottom edge.
    pub fn set_bar(&mut self, image: Option<RgbaImage>) {
        self.bar = self.overlay(image);
    }

    /// Shows an image in the middle, in place of a picture.
    pub fn set_message(&mut self, image: Option<RgbaImage>) {
        self.message = self.overlay(image);
    }

    fn overlay(&self, image: Option<RgbaImage>) -> Overlay {
        let image = image?;
        let (w, h) = image.dimensions();
        let texture = self.texture(w, h, Some(image.as_raw())).ok()?;
        Some((texture, [f64::from(w), f64::from(h)]))
    }

    /// Fills a window of the given size. The view may leave room at its bottom.
    pub fn draw(
        &self,
        [w, h]: [f64; 2],
        view: Option<&View>,
        shapes: &[Shape],
        look: &Look,
        broken: bool,
    ) {
        let gl = &self.gl;
        let ground = if broken { BROKEN } else { BACKGROUND };
        let [r, g, b] = ground.map(|v| f32::from(v) / 255.0);
        let checker = f32::from(u8::from(look.checkerboard));
        let uniform = |name| {
            // SAFETY: the program is valid.
            unsafe { gl.get_uniform_location(self.program, name) }
        };
        // SAFETY: the context is current.
        unsafe {
            gl.viewport(0, 0, w as i32, h as i32);
            gl.clear_color(r, g, b, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.uniform_4_f32(uniform("ground").as_ref(), r, g, b, checker);
            gl.uniform_3_f32_slice(uniform("tone").as_ref(), &look.tone());
        }
        let (rect, crop, turn) = (uniform("rect"), uniform("crop"), uniform("turn"));
        let quad = |tex: &Texture,
                    [x, y, tw, th]: [f64; 4],
                    part: &[f32; 4],
                    by: &Turn,
                    (small, large)| {
            if x >= w || y >= h || x + tw <= 0.0 || y + th <= 0.0 {
                return;
            }
            let [[a, b], [c, d]] = by.map(|row| row.map(|v| v as f32));
            // SAFETY: the context is current and owns every object used here.
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex.id));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, small as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, large as i32);
                gl.uniform_4_f32(
                    rect.as_ref(),
                    (x / w * 2.0 - 1.0) as f32,
                    (1.0 - y / h * 2.0) as f32,
                    (tw / w * 2.0) as f32,
                    (-th / h * 2.0) as f32,
                );
                gl.uniform_4_f32_slice(crop.as_ref(), part);
                gl.uniform_matrix_2_f32_slice(turn.as_ref(), false, &[a, b, c, d]);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        };
        let nearest = (glow::NEAREST, glow::NEAREST);
        let mipmaps = (glow::LINEAR_MIPMAP_LINEAR, glow::LINEAR);
        if let Some(view) = view {
            // Whole pixels keep a 100% image sharp.
            let [px, py] = view.pos.map(f64::round);
            let size = [self.size.0, self.size.1].map(f64::from);
            // A thumbnail may fill in for a larger image.
            let shrunk = view.img[0].max(view.img[1]) * view.zoom < size[0].max(size[1]);
            let filter = match look.anti_alias {
                false => nearest,
                true if shrunk => mipmaps,
                true => (glow::LINEAR, glow::LINEAR),
            };
            for tile in &self.tiles {
                let [x, y, tw, th] = tile.area.map(f64::from);
                // Two opposite corners, as offsets from the image's middle.
                let corners = [[x, y], [x + tw, y + th]].map(|c| {
                    let from = [0, 1].map(|i| c[i] / size[i] - 0.5);
                    [0, 1].map(|i| {
                        let to = view.turn[0][i] * from[0] + view.turn[1][i] * from[1];
                        (to + 0.5) * view.img[i] * view.zoom
                    })
                });
                let [start, end] = [f64::min, f64::max]
                    .map(|pick| [0, 1].map(|i| pick(corners[0][i], corners[1][i])));
                // Very long, thin images would otherwise fall between pixels.
                let [tw, th] = [0, 1].map(|i| (end[i] - start[i]).max(1.0));
                let place = [px + start[0], py + start[1], tw, th];
                if filter == mipmaps && !tile.mipmaps.replace(true) {
                    // SAFETY: the context is current and owns the texture.
                    unsafe {
                        gl.bind_texture(glow::TEXTURE_2D, Some(tile.texture.id));
                        gl.generate_mipmap(glow::TEXTURE_2D);
                    }
                }
                quad(&tile.texture, place, &tile.crop, &view.turn, filter);
            }
        }
        let whole = [0.0, 0.0, 1.0, 1.0];
        for (place, texture) in shapes {
            quad(texture, *place, &whole, &UPRIGHT, mipmaps);
        }
        // SAFETY: the context is current.
        unsafe { gl.uniform_3_f32(uniform("tone").as_ref(), 1.0, 0.0, 1.0) };
        let bar = self.bar.as_ref().map_or(0.0, |(_, size)| size[1]);
        if let Some((texture, [mw, mh])) = &self.message {
            let y = ((h - bar - mh) / 2.0).round();
            quad(texture, [0.0, y, *mw, *mh], &whole, &UPRIGHT, nearest);
        }
        if let Some((texture, [bw, bh])) = &self.bar {
            quad(texture, [0.0, h - bh, *bw, *bh], &whole, &UPRIGHT, nearest);
        }
    }
}
