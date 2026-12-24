//! Turns a file into upright sRGB pixels, or an error message.

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits, RgbaImage,
    metadata::Orientation,
};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_SIDE: u32 = 65_535;
const MAX_BYTES: u64 = 1 << 30;

pub struct Picture {
    /// Alpha is premultiplied, so that scaling does not bleed the hidden
    /// colour of transparent pixels.
    pub image: RgbaImage,
    /// The file is cut short, and only part of it could be decoded.
    pub incomplete: bool,
}

/// Decodes the first frame. Raising `cancel` makes it fail early if it can.
pub fn decode(path: &Path, cancel: Arc<AtomicBool>) -> Result<Picture, String> {
    guard(|| try_decode(path, cancel))
}

fn guard(decode: impl FnOnce() -> ImageResult<Picture>) -> Result<Picture, String> {
    // Nothing the closure touches is used again after a panic.
    match catch_unwind(AssertUnwindSafe(decode)) {
        // Some messages end in a line break.
        Ok(result) => result.map_err(|e| e.to_string().trim_end().into()),
        Err(_) => Err("the decoder crashed".into()),
    }
}

/// A file whose reads fail once the result is no longer wanted.
struct Cancellable {
    file: File,
    cancel: Arc<AtomicBool>,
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

fn try_decode(path: &Path, cancel: Arc<AtomicBool>) -> ImageResult<Picture> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES);

    let file = File::open(path)?;
    let mut reader = ImageReader::new(BufReader::new(Cancellable { file, cancel }));
    // The extension only matters when the content has no known signature.
    if let Ok(format) = ImageFormat::from_path(path) {
        reader.set_format(format);
    }
    let mut reader = reader.with_guessed_format()?;
    let format = reader.format();
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    // Not every backend enforces limits, so check here too.
    let (w, h) = decoder.dimensions();
    limits.check_dimensions(w, h)?;
    let raw = decoder.total_bytes();
    let rgba = u64::from(w) * u64::from(h) * 4;
    limits.reserve(raw.max(rgba))?;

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
        // These two leave the finished rows in our buffer.
        let partial = matches!(format, Some(ImageFormat::Png | ImageFormat::Bmp));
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
        1 => to_rgba(&mut pixels, channels, |[v]| v),
        2 => to_rgba(&mut pixels, channels, |s| {
            ((u32::from(u16::from_ne_bytes(s)) + 128) / 257) as u8
        }),
        // Floating point means linear light: Radiance, and some TIFFs.
        _ => to_rgba(&mut pixels, channels, |s| srgb(f32::from_ne_bytes(s))),
    }
    pixels.truncate(rgba as usize);
    pixels.shrink_to_fit();
    // Floating point was converted from linear light above.
    if let Some(profile) = profile.filter(|_| depth < 4) {
        to_srgb(&mut pixels, &profile);
    }
    if color.has_alpha() {
        premultiply(&mut pixels);
    }
    let image = RgbaImage::from_raw(w, h, pixels).expect("the buffer matches the size");
    let mut image = DynamicImage::ImageRgba8(image);
    image.apply_orientation(orientation);
    Ok(Picture {
        image: image.into_rgba8(),
        incomplete,
    })
}

/// Rewrites packed samples of `N` bytes as RGBA, in place.
fn to_rgba<const N: usize>(buf: &mut [u8], channels: usize, sample: impl Fn([u8; N]) -> u8) {
    if (N, channels) == (1, 4) {
        return;
    }
    let stride = N * channels;
    let count = buf.len() / stride.max(4);
    let convert = |i: usize| {
        let mut c = [0; 4];
        for (k, c) in c[..channels].iter_mut().enumerate() {
            let at = i * stride + k * N;
            *c = sample(buf[at..at + N].try_into().expect("N bytes"));
        }
        let [a, b, ..] = c;
        buf[i * 4..i * 4 + 4].copy_from_slice(&match channels {
            1 => [a, a, a, 255],
            2 => [a, a, a, b],
            3 => [a, b, c[2], 255],
            _ => c,
        });
    };
    // Growing pixels must start at the end, so as not to overwrite the rest.
    if stride < 4 {
        (0..count).rev().for_each(convert);
    } else {
        (0..count).for_each(convert);
    }
}

fn srgb(linear: f32) -> u8 {
    let v = linear.clamp(0.0, 1.0);
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0 + 0.5) as u8
}

/// Applies an embedded colour profile. An unusable one is ignored.
fn to_srgb(pixels: &mut [u8], profile: &[u8]) {
    let Ok(profile) = ColorProfile::new_from_slice(profile) else {
        return;
    };
    let layout = match profile.color_space {
        DataColorSpace::Rgb => Layout::Rgba,
        DataColorSpace::Gray => Layout::Gray,
        // CMYK data has already become RGB, so its profile no longer applies.
        _ => return,
    };
    let (srgb, options) = (ColorProfile::new_srgb(), TransformOptions::default());
    let Ok(transform) = profile.create_transform_8bit(layout, &srgb, Layout::Rgba, options) else {
        return;
    };
    if layout == Layout::Gray {
        let mut table = [0; 4 * 256];
        let levels: Vec<u8> = (0..=255).collect();
        if transform.transform(&levels, &mut table).is_ok() {
            for p in pixels.as_chunks_mut::<4>().0 {
                let at = usize::from(p[0]) * 4;
                p[..3].copy_from_slice(&table[at..at + 3]);
            }
        }
        return;
    }
    let mut source = [0; 16 << 10];
    for chunk in pixels.chunks_mut(source.len()) {
        let source = &mut source[..chunk.len()];
        source.copy_from_slice(chunk);
        if transform.transform(source, chunk).is_err() {
            return;
        }
    }
}

fn premultiply(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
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
        let result = decode(&path, Arc::default());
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
        assert_eq!(picture.image.get_pixel(0, 0).0, [100, 50, 0, 128]);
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
                picture.image.pixels().all(|p| p.0 == expected),
                "{expected:?}"
            );
        }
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
            assert_eq!(picture.image.dimensions(), (8, 8), "{format:?}");
            if format != Hdr {
                assert_eq!(
                    picture.image.get_pixel(4, 4).0,
                    [200, 90, 30, 255],
                    "{format:?}"
                );
            }
        }
        // Linear light becomes brighter in sRGB.
        assert_eq!([0.0, 0.5, 2.0].map(srgb), [0, 188, 255]);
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
                assert!((199..=201).contains(&cut.image.get_pixel(5, 5)[0]));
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
    fn applies_colour_profiles() {
        let profile = ColorProfile::new_display_p3().encode().unwrap();
        let mut pixels = [234, 51, 35, 77];
        to_srgb(&mut pixels, &profile);
        // The Display P3 value of pure sRGB red.
        assert!(
            pixels[0] >= 253 && pixels[1] <= 3 && pixels[2] <= 3,
            "{pixels:?}"
        );
        assert_eq!(pixels[3], 77);
        let gray = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        let mut pixels = [55, 55, 55, 77];
        to_srgb(&mut pixels, &gray);
        assert!((127..=129).contains(&pixels[0]), "{pixels:?}");
        assert_eq!(pixels, [pixels[0], pixels[0], pixels[0], 77]);
        let mut same = [1, 2, 3, 4];
        to_srgb(&mut same, b"not a profile");
        assert_eq!(same, [1, 2, 3, 4]);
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
        assert_eq!(guard(|| panic!()).err().unwrap(), "the decoder crashed");
    }

    #[test]
    fn cancelling_stops_a_decode() {
        let png = encode(RgbaImage::new(9, 9), ImageFormat::Png);
        let path = std::env::temp_dir().join(format!("goz-{}-cancel.png", std::process::id()));
        std::fs::write(&path, png).unwrap();
        let result = decode(&path, Arc::new(AtomicBool::new(true)));
        std::fs::remove_file(path).unwrap();
        assert!(result.err().unwrap().contains("cancelled"));
    }
}
