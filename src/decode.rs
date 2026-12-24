//! Turns a file into upright RGBA pixels, or an error message.

use image::{DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage};
use std::{
    panic::{UnwindSafe, catch_unwind},
    path::Path,
};

const MAX_SIDE: u32 = 65_535;
const MAX_BYTES: u64 = 1 << 30;

/// Decodes the first frame. Alpha is premultiplied, so that scaling does not
/// bleed the hidden colour of transparent pixels.
pub fn decode(path: &Path) -> Result<RgbaImage, String> {
    guard(|| try_decode(path))
}

fn guard(
    decode: impl FnOnce() -> image::ImageResult<RgbaImage> + UnwindSafe,
) -> Result<RgbaImage, String> {
    match catch_unwind(decode) {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err("the decoder crashed".into()),
    }
}

fn try_decode(path: &Path) -> image::ImageResult<RgbaImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES);

    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    // Not every backend enforces limits, so check here too.
    let (w, h) = decoder.dimensions();
    limits.check_dimensions(w, h)?;
    let rgba = u64::from(w) * u64::from(h) * 4;
    limits.reserve(decoder.total_bytes().max(rgba))?;

    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let has_alpha = image.color().has_alpha();
    let mut pixels = image.into_rgba8();
    if has_alpha {
        for p in pixels.pixels_mut() {
            let a = u16::from(p[3]);
            for c in &mut p.0[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_bytes(name: &str, bytes: &[u8]) -> Result<RgbaImage, String> {
        let path = std::env::temp_dir().join(format!("goz-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let result = decode(&path);
        std::fs::remove_file(path).unwrap();
        result
    }

    #[test]
    fn premultiplies_and_ignores_a_wrong_extension() {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(1, 1, image::Rgba([200, 100, 0, 128]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let image = decode_bytes("wrong.jpg", png.get_ref()).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [100, 50, 0, 128]);
    }

    #[test]
    fn refuses_too_many_pixels_before_allocating() {
        // A bitmap header alone: 60000x60000, 24 bits per pixel.
        let mut bmp = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
        bmp.extend([60_000u32.to_le_bytes(); 2].concat());
        bmp.extend([1, 0, 24, 0]);
        bmp.resize(54, 0);
        let error = decode_bytes("big.bmp", &bmp).unwrap_err();
        assert!(error.contains("limit"), "{error}");
    }

    #[test]
    fn a_decoder_panic_becomes_an_error() {
        assert_eq!(guard(|| panic!()).unwrap_err(), "the decoder crashed");
    }
}
