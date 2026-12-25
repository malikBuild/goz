//! Turns a file into upright sRGB frames, or an error message.

use crate::{color, jxl::Jxl, photo, runner::Runner, watch::Stamp};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits,
    RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::{LoopCount, Orientation},
};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub const MAX_SIDE: u32 = 65_535;
pub const MAX_BYTES: u64 = 1 << 30;

pub struct Frame {
    /// Alpha is premultiplied, so that scaling does not bleed the hidden
    /// colour of transparent pixels.
    pub image: RgbaImage,
    pub delay: Duration,
}

impl Frame {
    pub fn new(image: RgbaImage, delay: Duration) -> Self {
        // Like browsers, take delays too short to be meant as unset.
        let delay = if delay <= Duration::from_millis(10) {
            Duration::from_millis(100)
        } else {
            delay
        };
        Frame { image, delay }
    }
}

pub struct Picture {
    /// The first one of an animation.
    pub frame: Frame,
    /// How often an animation plays; `None` for a still image.
    pub plays: Option<LoopCount>,
    /// The file is damaged, and only part of it could be decoded.
    pub incomplete: bool,
    /// The size of the whole image; the frame of a thumbnail is smaller.
    pub size: (u32, u32),
    pub about: About,
}

/// What the info panel says about a file.
#[derive(Clone, Default)]
pub struct About {
    pub format: String,
    /// What the file was like before it was read. Set by `app`.
    pub stamp: Stamp,
    pub notes: photo::Notes,
}

impl Picture {
    pub fn new(frame: Frame, plays: Option<LoopCount>, incomplete: bool) -> Self {
        Picture {
            size: frame.image.dimensions(),
            frame,
            plays,
            incomplete,
            about: About::default(),
        }
    }

    pub fn bytes(&self) -> usize {
        self.frame.image.len()
    }
}

pub struct Animation {
    pub plays: LoopCount,
    pub frames: Box<dyn Iterator<Item = Result<Frame, String>>>,
}

/// Decodes a still image, or the first frame of an animation. Raising the
/// runner's `cancel` makes it fail early if it can.
pub fn decode(path: &Path, runner: Runner) -> Result<Picture, String> {
    guard(|| {
        let mut input = open(path, &runner)?;
        if is_jxl(&mut input)? {
            let mut jxl = Jxl::new(input, runner)?;
            let (frame, incomplete) = jxl.next_frame()?.ok_or("no image in the file")?;
            let mut picture = Picture::new(frame, jxl.plays, incomplete);
            picture.about.format = "JPEG XL".into();
            picture.about.notes = photo::in_block(jxl.exif());
            return Ok(picture);
        }
        let format = format(path, &mut input);
        let animation = animation(path, runner.clone())?;
        let first = animation.and_then(|mut a| Some((a.frames.next()?.ok()?, a.plays)));
        let mut picture = match first {
            Some((frame, plays)) => Picture::new(frame, Some(plays), false),
            None => still(path, input, format, &runner).map_err(message)?,
        };
        picture.about.format = format.map_or(String::new(), |f| format!("{f:?}").to_uppercase());
        if let Ok(mut input) = open(path, &runner) {
            picture.about.notes = photo::in_file(&mut input);
        }
        Ok(picture)
    })
}

/// Finds the format by the start of the file, or else by its name.
fn format(path: &Path, input: &mut Input) -> Option<ImageFormat> {
    let head = input.fill_buf().ok()?;
    let known = image::guess_format(head).ok();
    known.or_else(|| ImageFormat::from_path(path).ok())
}

/// Opens the frames of an animation, from the first one. `None` for stills.
pub fn animation(path: &Path, runner: Runner) -> Result<Option<Animation>, String> {
    let mut input = open(path, &runner)?;
    if is_jxl(&mut input)? {
        let mut jxl = Jxl::new(input, runner)?;
        return Ok(jxl.plays.map(|plays| Animation {
            plays,
            frames: Box::new(std::iter::from_fn(move || {
                Some(jxl.next_frame().transpose()?.map(|(frame, _)| frame))
            })),
        }));
    }
    let reader = ImageReader::new(input)
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let format = reader.format();
    animate(format, reader.into_inner()).map_err(message)
}

fn animate(format: Option<ImageFormat>, mut input: Input) -> ImageResult<Option<Animation>> {
    Ok(Some(match format {
        Some(ImageFormat::Gif) => {
            // Without this block a GIF plays once, which the decoder hides.
            // With it, the count tells how often to repeat after that.
            let head = input.fill_buf()?;
            let loops = head.windows(11).any(|w| w == b"NETSCAPE2.0");
            let mut gif = GifDecoder::new(input)?;
            let finish = finisher(&mut gif)?;
            let mut animation = frames(gif, finish);
            animation.plays = match animation.plays {
                _ if !loops => LoopCount::Finite(NonZeroU32::MIN),
                LoopCount::Finite(n) => LoopCount::Finite(n.saturating_add(1)),
                LoopCount::Infinite => LoopCount::Infinite,
            };
            animation
        }
        Some(ImageFormat::WebP) => {
            let mut webp = WebPDecoder::new(input)?;
            if !webp.has_animation() {
                return Ok(None);
            }
            let finish = finisher(&mut webp)?;
            frames(webp, finish)
        }
        Some(ImageFormat::Png) => {
            let mut png = PngDecoder::new(input)?;
            if !png.is_apng()? {
                return Ok(None);
            }
            let finish = finisher(&mut png)?;
            frames(png.apng()?, finish)
        }
        _ => return Ok(None),
    }))
}

fn frames(
    decoder: impl AnimationDecoder<'static>,
    finish: impl Fn(RgbaImage) -> RgbaImage + 'static,
) -> Animation {
    Animation {
        plays: decoder.loop_count(),
        frames: Box::new(decoder.into_frames().map(move |frame| {
            let frame = frame.map_err(message)?;
            let delay = frame.delay().into();
            Ok(Frame::new(finish(frame.into_buffer()), delay))
        })),
    }
}

/// Checks the size, and returns what to do with each frame.
fn finisher<D: ImageDecoder>(
    decoder: &mut D,
) -> ImageResult<impl Fn(RgbaImage) -> RgbaImage + use<D>> {
    let (w, h) = decoder.dimensions();
    let mut limits = limits();
    limits.check_dimensions(w, h)?;
    limits.reserve(u64::from(w) * u64::from(h) * 4)?;
    decoder.set_limits(limits)?;
    let profile = decoder.icc_profile().unwrap_or(None);
    let transform = profile.and_then(|p| color::transform(&p));
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok(move |mut image: RgbaImage| {
        if let Some(transform) = &transform {
            color::convert(&mut image, transform);
        }
        color::premultiply(&mut image);
        upright(image, orientation)
    })
}

fn upright(image: RgbaImage, orientation: Orientation) -> RgbaImage {
    let mut image = DynamicImage::ImageRgba8(image);
    image.apply_orientation(orientation);
    image.into_rgba8()
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES);
    limits
}

/// Some messages end in a line break.
fn message(error: image::ImageError) -> String {
    error.to_string().trim_end().into()
}

/// Turns a decoder's panic into an error.
pub fn guard<T>(decode: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // Nothing the closure touches is used again after a panic.
    catch_unwind(AssertUnwindSafe(decode)).unwrap_or(Err("the decoder crashed".into()))
}

/// A file whose reads fail once the result is no longer wanted.
pub struct Cancellable {
    file: File,
    cancel: Arc<AtomicBool>,
}

pub type Input = BufReader<Cancellable>;

fn open(path: &Path, runner: &Runner) -> Result<Input, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let cancel = runner.cancel.clone();
    // Large enough to hold the head of a GIF, which `animate` searches.
    Ok(BufReader::with_capacity(
        64 << 10,
        Cancellable { file, cancel },
    ))
}

fn is_jxl(input: &mut Input) -> Result<bool, String> {
    let head = input.fill_buf().map_err(|e| e.to_string())?;
    Ok(head.starts_with(b"\xFF\x0A") || head.starts_with(b"\0\0\0\x0CJXL \r\n\x87\n"))
}

impl Read for Cancellable {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.file.read(buf)
    }
}

impl Seek for Cancellable {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

fn still(
    path: &Path,
    input: Input,
    format: Option<ImageFormat>,
    runner: &Runner,
) -> ImageResult<Picture> {
    let mut limits = limits();
    let mut reader = ImageReader::new(input);
    if let Some(format) = format {
        reader.set_format(format);
    }
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    // Not every backend enforces limits, so check here too.
    let (w, h) = decoder.dimensions();
    limits.check_dimensions(w, h)?;
    let raw = decoder.total_bytes();
    let rgba = u64::from(w) * u64::from(h) * 4;
    limits.reserve(raw.max(rgba))?;
    if !runner.accepts(rgba) {
        limits.reserve(u64::MAX)?;
    }

    let color = decoder.color_type();
    let profile = decoder.icc_profile().unwrap_or(None);
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    // Decoding and conversion share one buffer, to keep the peak low.
    let mut pixels = vec![0; raw.max(rgba) as usize];
    let decoded = decoder.read_image(&mut pixels[..raw as usize]);
    let channels = usize::from(color.channel_count());
    let depth = usize::from(color.bytes_per_pixel()) / channels;
    let mut incomplete = false;
    if let Err(e) = decoded {
        // These leave the finished rows in our buffer.
        let partial = matches!(
            format,
            Some(ImageFormat::Png | ImageFormat::Bmp | ImageFormat::Gif)
        );
        if !partial || pixels.iter().all(|&b| b == 0) {
            return Err(e);
        }
        incomplete = true;
        if depth == 2 && cfg!(target_endian = "little") {
            // The PNG decoder swaps bytes only after the last row.
            pixels
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .for_each(|s| s.reverse());
        }
    } else if format == Some(ImageFormat::Jpeg) {
        incomplete = !jpeg_has_end(&std::fs::read(path)?);
    }

    match depth {
        1 => color::to_rgba(&mut pixels, channels, |[v]| v),
        2 => color::to_rgba(&mut pixels, channels, |s| {
            ((u32::from(u16::from_ne_bytes(s)) + 128) / 257) as u8
        }),
        // Floating point means linear light: Radiance, and some TIFFs.
        _ => color::to_rgba(&mut pixels, channels, |s| {
            color::srgb(f32::from_ne_bytes(s))
        }),
    }
    pixels.truncate(rgba as usize);
    pixels.shrink_to_fit();
    // Floating point was converted from linear light above.
    let profile = profile.filter(|_| depth < 4);
    if let Some(transform) = profile.and_then(|p| color::transform(&p)) {
        color::convert(&mut pixels, &transform);
    }
    if color.has_alpha() {
        color::premultiply(&mut pixels);
    }
    let image = RgbaImage::from_raw(w, h, pixels).expect("the buffer matches the size");
    let frame = Frame::new(upright(image, orientation), Duration::ZERO);
    Ok(Picture::new(frame, None, incomplete))
}

/// Whether the main image reaches its end marker. The decoder does not say.
fn jpeg_has_end(data: &[u8]) -> bool {
    // Skip the header segments: a thumbnail in there has its own end marker.
    let mut at = 2;
    while let Some(&[0xFF, marker, hi, lo]) = data.get(at..at + 4) {
        at += 2 + usize::from(u16::from_be_bytes([hi, lo]));
        if marker == 0xDA {
            break;
        }
    }
    data.get(at..)
        .is_some_and(|rest| rest.windows(2).any(|m| m == [0xFF, 0xD9]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn decode_bytes(name: &str, bytes: &[u8]) -> Result<Picture, String> {
        let path = std::env::temp_dir().join(format!("goz-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let result = decode(&path, Runner::default());
        std::fs::remove_file(path).unwrap();
        result
    }

    fn encode(image: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut bytes = io::Cursor::new(Vec::new());
        image.into().write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn noise(x: u32, y: u32) -> u8 {
        (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503_551)).to_be_bytes()[1]
    }

    #[test]
    fn premultiplies_and_ignores_a_wrong_extension() {
        let png = RgbaImage::from_pixel(1, 1, Rgba([200, 100, 0, 128]));
        let picture = decode_bytes("wrong.jpg", &encode(png, ImageFormat::Png)).unwrap();
        assert_eq!(picture.frame.image.get_pixel(0, 0).0, [100, 50, 0, 128]);
        assert!(!picture.incomplete);
    }

    #[test]
    fn converts_every_sample_layout() {
        let v = [10u8, 200, 90, 255];
        let wide = v.map(|v| u16::from(v) * 257);
        let gray = [10, 10, 10, 255];
        for (image, expected) in [
            (
                image::GrayImage::from_pixel(5, 3, image::Luma([10])).into(),
                gray,
            ),
            (
                image::GrayAlphaImage::from_pixel(5, 3, image::LumaA([10, 255])).into(),
                gray,
            ),
            (
                image::RgbImage::from_pixel(5, 3, image::Rgb([10, 200, 90])).into(),
                v,
            ),
            (RgbaImage::from_pixel(5, 3, Rgba(v)).into(), v),
            (
                DynamicImage::ImageLuma16(image::ImageBuffer::from_pixel(
                    5,
                    3,
                    image::Luma([wide[0]]),
                )),
                gray,
            ),
            (
                DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(5, 3, Rgba(wide))),
                v,
            ),
        ] {
            let picture = decode_bytes("layout.png", &encode(image, ImageFormat::Png)).unwrap();
            assert!(
                picture.frame.image.pixels().all(|p| p.0 == expected),
                "{expected:?}"
            );
        }
    }

    #[test]
    fn tells_format_and_exif() {
        let exif = photo::block(&[(exif::Tag::Model, "K-1")], &[]);
        let expected = [("Camera", "K-1".into()), ("ISO", "200".into())];

        let image = image::RgbImage::new(8, 8);
        let mut webp = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut webp);
        image::ImageEncoder::set_exif_metadata(&mut encoder, exif.clone()).unwrap();
        image.write_with_encoder(encoder).unwrap();

        // A JPEG with the block after its first marker.
        let mut jpeg = encode(image, ImageFormat::Jpeg);
        let length = (exif.len() as u16 + 8).to_be_bytes();
        let segment = [b"\xFF\xE1", &length[..], b"Exif\0\0", &exif].concat();
        let plain = jpeg.clone();
        jpeg.splice(2..2, segment);

        // JPEG XL in a container.
        let part = |name: &[u8; 4], data: &[&[u8]]| {
            let data = data.concat();
            [&(data.len() as u32 + 8).to_be_bytes(), &name[..], &data].concat()
        };
        let still = include_bytes!("../testdata/3x3a_srgb_lossless.jxl");
        let jxl = [
            part(b"JXL ", &[b"\r\n\x87\n"]),
            part(b"ftyp", &[b"jxl \0\0\0\0jxl "]),
            part(b"Exif", &[&[0, 0, 0, 2, 9, 9], &exif]),
            part(b"jxlc", &[still]),
        ]
        .concat();

        for (name, bytes, format, notes) in [
            ("exif.webp", webp, "WEBP", &expected[..]),
            ("exif.jpg", jpeg.clone(), "JPEG", &expected),
            ("exif.jxl", jxl, "JPEG XL", &expected),
            ("none.jpg", plain, "JPEG", &[]),
            ("none.jxl", still.to_vec(), "JPEG XL", &[]),
        ] {
            let about = decode_bytes(name, &bytes).unwrap().about;
            assert_eq!(about.format, format);
            assert_eq!(about.notes, notes, "{name}");
        }
        // The image does not depend on it.
        jpeg[12..12 + exif.len()].fill(0xFF);
        assert!(
            decode_bytes("bad.jpg", &jpeg)
                .unwrap()
                .about
                .notes
                .is_empty()
        );
    }

    #[test]
    fn opens_every_still_format() {
        use ImageFormat::*;
        for format in [Bmp, Farbfeld, Gif, Hdr, Ico, Png, Pnm, Qoi, Tga, Tiff, WebP] {
            let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 90, 30]));
            let image = DynamicImage::from(image);
            let image = match format {
                Farbfeld => image.into_rgba16().into(),
                Hdr => image.into_rgb32f().into(),
                Ico => image.into_rgba8().into(),
                _ => image,
            };
            // The extension has to match for TGA, which has no signature.
            let name = format!("all.{}", format.extensions_str()[0]);
            let picture = decode_bytes(&name, &encode(image, format)).unwrap();
            assert_eq!(picture.frame.image.dimensions(), (8, 8), "{format:?}");
            if format != Hdr {
                assert_eq!(
                    picture.frame.image.get_pixel(4, 4).0,
                    [200, 90, 30, 255],
                    "{format:?}"
                );
            }
        }
    }

    /// Frames as (delay in ms, first pixel), plays, and whether it is broken.
    type Played = (Vec<(u128, [u8; 4])>, Option<u32>, bool);

    fn play(name: &str, bytes: &[u8]) -> Played {
        let path = std::env::temp_dir().join(format!("goz-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let first = decode(&path, Runner::default()).unwrap();
        assert!(first.plays.is_some());
        let mut animation = animation(&path, Runner::default()).unwrap().unwrap();
        std::fs::remove_file(path).unwrap();
        let (mut frames, mut broken) = (Vec::new(), false);
        for frame in &mut animation.frames {
            match frame {
                Ok(f) => frames.push((f.delay.as_millis(), f.image.get_pixel(0, 0).0)),
                Err(_) => {
                    broken = true;
                    break;
                }
            }
        }
        let plays = match animation.plays {
            LoopCount::Infinite => None,
            LoopCount::Finite(n) => Some(n.get()),
        };
        (frames, plays, broken)
    }

    const COLOURS: [[u8; 4]; 3] = [[200, 0, 0, 255], [0, 200, 0, 255], [0, 0, 200, 255]];
    /// The file's delays, and those expected of the player.
    const DELAYS: [(u32, u128); 3] = [(50, 50), (10, 100), (300, 300)];

    fn expected() -> Vec<(u128, [u8; 4])> {
        DELAYS.iter().map(|d| d.1).zip(COLOURS).collect()
    }

    fn gif(repeat: Option<image::codecs::gif::Repeat>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).unwrap();
        }
        for ((ms, _), colour) in DELAYS.into_iter().zip(COLOURS) {
            let image = RgbaImage::from_pixel(8, 8, Rgba(colour));
            let delay = image::Delay::from_numer_denom_ms(ms, 1);
            let frame = image::Frame::from_parts(image, 0, 0, delay);
            encoder.encode_frame(frame).unwrap();
        }
        drop(encoder);
        bytes
    }

    #[test]
    fn plays_gif() {
        use image::codecs::gif::Repeat;
        for (repeat, plays) in [
            (None, Some(1)),
            (Some(Repeat::Finite(2)), Some(3)),
            (Some(Repeat::Infinite), None),
        ] {
            assert_eq!(play("a.gif", &gif(repeat)), (expected(), plays, false));
        }
    }

    #[test]
    fn a_cut_gif_keeps_its_good_frames() {
        let bytes = gif(None);
        let (frames, _, broken) = play("cut.gif", &bytes[..bytes.len() - 20]);
        assert_eq!((frames, broken), (expected()[..2].to_vec(), true));
    }

    #[test]
    fn plays_apng() {
        fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            let body = [kind, data].concat();
            let crc = body.iter().fold(!0u32, |crc, &b| {
                (0..8).fold(crc ^ u32::from(b), |c, _| {
                    (c >> 1) ^ (0xEDB8_8320 * (c & 1))
                })
            });
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(body);
            png.extend((!crc).to_be_bytes());
        }
        let mut png = Vec::new();
        let mut sequence = 0u32;
        for ((ms, _), colour) in DELAYS.into_iter().zip(COLOURS) {
            let still = encode(RgbaImage::from_pixel(8, 8, Rgba(colour)), ImageFormat::Png);
            if sequence == 0 {
                // The signature and the header chunk.
                png.extend(&still[..33]);
                chunk(&mut png, b"acTL", &[0, 0, 0, 3, 0, 0, 0, 2]);
            }
            let mut control = [sequence, 8, 8, 0, 0].map(u32::to_be_bytes).concat();
            control.extend((ms as u16).to_be_bytes());
            control.extend(1000u16.to_be_bytes());
            control.extend([0, 0]);
            chunk(&mut png, b"fcTL", &control);
            let at = still.windows(4).position(|w| w == b"IDAT").unwrap();
            let len = u32::from_be_bytes(still[at - 4..at].try_into().unwrap());
            let data = &still[at + 4..at + 4 + len as usize];
            if sequence == 0 {
                chunk(&mut png, b"IDAT", data);
                sequence = 1;
            } else {
                let data = [&(sequence + 1).to_be_bytes(), data].concat();
                chunk(&mut png, b"fdAT", &data);
                sequence += 2;
            }
        }
        chunk(&mut png, b"IEND", &[]);
        assert_eq!(play("a.png", &png), (expected(), Some(2), false));
    }

    #[test]
    fn plays_webp() {
        fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            [kind, &(data.len() as u32).to_le_bytes()[..], data].concat()
        }
        // Flags for animation and alpha, then the size less one.
        let mut body = b"WEBP".to_vec();
        body.extend(chunk(b"VP8X", &[0x12, 0, 0, 0, 7, 0, 0, 7, 0, 0]));
        body.extend(chunk(b"ANIM", &[0, 0, 0, 0, 2, 0]));
        for ((ms, _), colour) in DELAYS.into_iter().zip(COLOURS) {
            let still = encode(RgbaImage::from_pixel(8, 8, Rgba(colour)), ImageFormat::WebP);
            let [a, b, c, _] = ms.to_le_bytes();
            let head = [0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, a, b, c, 0];
            body.extend(chunk(b"ANMF", &[&head, &still[12..]].concat()));
        }
        let webp = chunk(b"RIFF", &body);
        assert_eq!(play("a.webp", &webp), (expected(), Some(2), false));
    }

    // The files in testdata come from the jxl crate.
    #[test]
    fn opens_jpeg_xl() {
        let alpha = include_bytes!("../testdata/3x3a_srgb_lossless.jxl");
        let picture = decode_bytes("wrong.png", alpha).unwrap();
        assert!(picture.plays.is_none() && !picture.incomplete);
        let image = &picture.frame.image;
        assert_eq!(image.dimensions(), (3, 3));
        assert_eq!(image.get_pixel(0, 0).0, [128, 0, 0, 128], "premultiplied");
        assert_eq!(image.get_pixel(0, 1).0, [65, 31, 31, 128]);

        let upright = include_bytes!("../testdata/orientation1_identity.jxl");
        let turned = include_bytes!("../testdata/orientation6_rotate_90_cw.jxl");
        let [a, b] = [&upright[..], turned].map(|f| decode_bytes("turn.jxl", f).unwrap());
        let expected = image::imageops::rotate90(&a.frame.image);
        assert!(b.frame.image == expected, "turned once");
    }

    #[test]
    fn plays_jpeg_xl() {
        let bytes = include_bytes!("../testdata/animation_seek_keyframe_then_patches.jxl");
        let (frames, plays, broken) = play("a.jxl", bytes);
        assert_eq!(frames.iter().map(|f| f.0).collect::<Vec<_>>(), [83; 6]);
        assert_eq!((plays, broken), (None, false));
        let (frames, _, broken) = play("cut.jxl", &bytes[..bytes.len() - 9]);
        assert!(broken && (1..6).contains(&frames.len()));
    }

    /// Reads every file in `GOZ_JXL`, such as the samples of the jxl crate.
    #[test]
    #[ignore = "needs a folder of files"]
    fn survives_a_folder_of_jpeg_xl() {
        let dir = std::env::var_os("GOZ_JXL").expect("GOZ_JXL is not set");
        let (mut good, mut all) = (0, 0);
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|e| e == "jxl") {
                let result = guard(|| {
                    let still = decode(&path, Runner::default())?;
                    let animation = animation(&path, Runner::default())?;
                    Ok((still.incomplete, animation.map(|a| a.frames.count())))
                });
                all += 1;
                good += usize::from(result.is_ok());
                println!("{}: {result:?}", path.display());
            }
        }
        println!("{good} of {all} files opened");
    }

    #[test]
    fn shows_the_decoded_part_of_cut_files() {
        let image = image::RgbImage::from_fn(300, 300, |x, y| image::Rgb([noise(x, y) | 1; 3]));
        let wide = image::ImageBuffer::from_fn(300, 300, |x, y| {
            image::Luma([u16::from_be_bytes([200, noise(x, y)])])
        });
        for (name, bytes) in [
            ("cut.png", encode(image.clone(), ImageFormat::Png)),
            ("cut.bmp", encode(image.clone(), ImageFormat::Bmp)),
            ("cut.jpg", encode(image, ImageFormat::Jpeg)),
            (
                "cut16.png",
                encode(DynamicImage::ImageLuma16(wide), ImageFormat::Png),
            ),
        ] {
            assert!(!decode_bytes(name, &bytes).unwrap().incomplete, "{name}");
            let cut = decode_bytes(name, &bytes[..bytes.len() / 2]).unwrap();
            assert!(cut.incomplete, "{name}");
            if name == "cut16.png" {
                assert!((199..=201).contains(&cut.frame.image.get_pixel(5, 5)[0]));
            }
        }
    }

    #[test]
    fn a_jpeg_thumbnail_does_not_count_as_the_end() {
        let header = [
            0xFF, 0xD8, 0xFF, 0xE1, 0, 4, 0xFF, 0xD9, 0xFF, 0xDA, 0, 2, 1, 2,
        ];
        assert!(!jpeg_has_end(&header));
        assert!(jpeg_has_end(&[&header[..], &[0xFF, 0xD9, 7, 7]].concat()));
    }

    #[test]
    fn refuses_too_many_pixels_before_allocating() {
        // A bitmap header alone: 60000x60000, 24 bits per pixel.
        let mut bmp = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
        bmp.extend([60_000u32.to_le_bytes(); 2].concat());
        bmp.extend([1, 0, 24, 0]);
        bmp.resize(54, 0);
        let error = decode_bytes("big.bmp", &bmp).err().unwrap();
        assert!(error.contains("limit"), "{error}");
    }

    #[test]
    fn a_decoder_panic_becomes_an_error() {
        assert_eq!(
            guard::<()>(|| panic!()).err().unwrap(),
            "the decoder crashed"
        );
    }

    #[test]
    fn preloads_give_up_on_large_images() {
        let png = encode(RgbaImage::new(9, 9), ImageFormat::Png);
        let path = std::env::temp_dir().join(format!("goz-{}-large.png", std::process::id()));
        std::fs::write(&path, png).unwrap();
        for (limit, urgent, opens) in [(323, false, false), (324, false, true), (323, true, true)] {
            let runner = Runner {
                limit,
                ..Default::default()
            };
            runner.urgent.store(urgent, Ordering::Relaxed);
            assert_eq!(decode(&path, runner).is_ok(), opens);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancelling_stops_a_decode() {
        let png = encode(RgbaImage::new(9, 9), ImageFormat::Png);
        let path = std::env::temp_dir().join(format!("goz-{}-cancel.png", std::process::id()));
        std::fs::write(&path, png).unwrap();
        let result = {
            let runner = Runner::default();
            runner.cancel.store(true, Ordering::Relaxed);
            decode(&path, runner)
        };
        std::fs::remove_file(path).unwrap();
        assert!(result.err().unwrap().contains("cancelled"));
    }
}
