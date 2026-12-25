//! Converts pixels to 8-bit sRGB with premultiplied alpha.

use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor, TransformOptions};
use std::sync::Arc;

/// Rewrites packed samples of `N` bytes as RGBA, in place.
pub fn to_rgba<const N: usize>(buf: &mut [u8], channels: usize, sample: impl Fn([u8; N]) -> u8) {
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

pub fn srgb(linear: f32) -> u8 {
    let v = linear.clamp(0.0, 1.0);
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0 + 0.5) as u8
}

pub type Transform = Arc<Transform8BitExecutor>;

/// A conversion from an embedded colour profile. `None` for an unusable one.
pub fn transform(profile: &[u8]) -> Option<Transform> {
    let mut profile = ColorProfile::new_from_slice(profile).ok()?;
    let srgb = ColorProfile::new_srgb();
    match profile.color_space {
        DataColorSpace::Rgb => {}
        // Our gray pixels are RGB already, so use an RGB profile with the same curve.
        DataColorSpace::Gray => {
            let curve = Some(profile.gray_trc?);
            profile = ColorProfile::new_srgb();
            profile.cicp = None;
            profile.red_trc = curve.clone();
            profile.green_trc = curve.clone();
            profile.blue_trc = curve;
        }
        // CMYK data has already become RGB, so its profile no longer applies.
        _ => return None,
    }
    let options = TransformOptions::default();
    let transform = profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, options);
    transform.ok()
}

pub fn convert(pixels: &mut [u8], transform: &Transform) {
    let mut source = [0; 16 << 10];
    for chunk in pixels.chunks_mut(source.len()) {
        let source = &mut source[..chunk.len()];
        source.copy_from_slice(chunk);
        let done = transform.transform(source, chunk);
        done.expect("the layouts and lengths match");
    }
}

pub fn premultiply(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_light_becomes_brighter() {
        assert_eq!([0.0, 0.5, 2.0].map(srgb), [0, 188, 255]);
    }

    #[test]
    fn applies_colour_profiles() {
        let profile = ColorProfile::new_display_p3().encode().unwrap();
        let mut pixels = [234, 51, 35, 77];
        convert(&mut pixels, &transform(&profile).unwrap());
        // The Display P3 value of pure sRGB red.
        assert!(
            pixels[0] >= 253 && pixels[1] <= 3 && pixels[2] <= 3,
            "{pixels:?}"
        );
        assert_eq!(pixels[3], 77);
        let gray = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        let mut pixels = [55, 55, 55, 77];
        convert(&mut pixels, &transform(&gray).unwrap());
        assert!((127..=129).contains(&pixels[0]), "{pixels:?}");
        assert_eq!(pixels, [pixels[0], pixels[0], pixels[0], 77]);
        assert!(transform(b"not a profile").is_none());
    }
}
