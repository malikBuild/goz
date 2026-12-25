//! JPEG XL, stills and animations.

use crate::{
    color::{self, Transform},
    decode::{Frame, Input, MAX_BYTES, MAX_SIDE},
    runner::Runner,
};
use image::{RgbaImage, metadata::LoopCount};
use jxl::api::{
    AlphaMode, Event, ExtraChannel, JxlAuxBoxType, JxlColorEncoding, JxlColorProfile, JxlDecoder,
    JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner, JxlPixelFormat, JxlPrimaries,
    ProfileLevel,
};
use std::{num::NonZeroU32, sync::Mutex, time::Duration};

pub struct Jxl {
    input: Input,
    decoder: JxlDecoder,
    runner: Runner,
    size: [usize; 2],
    alpha: bool,
    to_srgb: Option<Transform>,
    /// `None` for a still image.
    pub plays: Option<LoopCount>,
    started: bool,
    finished: bool,
}

/// `None` if the pixels are sRGB already.
fn to_srgb(profile: &JxlColorProfile) -> Option<Transform> {
    use JxlColorEncoding::{GrayscaleColorSpace, RgbColorSpace};
    let profile = match profile.clone() {
        // Gray pixels are decoded to RGB, and only RGB profiles tone map HDR.
        JxlColorProfile::Simple(GrayscaleColorSpace {
            white_point,
            transfer_function,
            rendering_intent,
        }) => JxlColorProfile::Simple(RgbColorSpace {
            white_point,
            primaries: JxlPrimaries::SRGB,
            transfer_function,
            rendering_intent,
        }),
        other => other,
    };
    let srgb = JxlColorProfile::Simple(JxlColorEncoding::srgb(false));
    if profile.same_color_encoding(&srgb) {
        return None;
    }
    color::transform(&profile.try_as_icc()?)
}

impl Jxl {
    pub fn new(mut input: Input, mut runner: Runner) -> Result<Self, String> {
        let mut options = JxlDecoderOptions::default();
        // Profiles apply to straight alpha; it is premultiplied after that.
        options.alpha_mode = AlphaMode::Unpremultiplied;
        options.max_profile_level = ProfileLevel::Main10;
        options.request_aux_boxes = vec![JxlAuxBoxType::EXIF];
        options.sample_limit = Some(MAX_BYTES as usize / 4);
        let mut decoder = JxlDecoder::new(options);
        match decoder.process(&mut input, None, Some(&mut runner)) {
            Ok(Event::BasicInfo) => {}
            Ok(_) => return Err("unexpected end of file".into()),
            Err(e) => return Err(e.to_string()),
        }
        let info = decoder.basic_info().expect("it was just announced");
        let (w, h) = info.size;
        let bytes = (w as u64).saturating_mul(h as u64).saturating_mul(4);
        if w.max(h) > MAX_SIDE as usize || bytes > MAX_BYTES {
            return Err(format!("too large: {w}x{h}"));
        }
        if !runner.accepts(bytes) {
            return Err("too large to load in advance".into());
        }
        let channels = &info.extra_channels;
        let alpha = channels.iter().any(|c| c.ec_type == ExtraChannel::Alpha);
        let plays = info
            .animation
            .as_ref()
            .map(|a| NonZeroU32::new(a.num_loops).map_or(LoopCount::Infinite, LoopCount::Finite));
        let format = JxlPixelFormat::rgba8(channels.len());
        decoder
            .set_pixel_format(format)
            .map_err(|e| e.to_string())?;
        let to_srgb = decoder.output_color_profile().and_then(to_srgb);
        Ok(Jxl {
            input,
            decoder,
            runner,
            size: [w, h],
            alpha,
            to_srgb,
            plays,
            started: false,
            finished: false,
        })
    }

    /// The Exif data, if it comes before the image and is not compressed.
    pub fn exif(&self) -> Vec<u8> {
        let boxes = self.decoder.aux_boxes(JxlAuxBoxType::EXIF);
        let data = boxes.iter().find(|b| !b.is_compressed());
        // A number tells how far on it starts.
        let data = data.and_then(|b| {
            let (skip, data) = b.raw_data().split_first_chunk()?;
            data.get(u32::from_be_bytes(*skip) as usize..)
        });
        data.unwrap_or_default().into()
    }

    /// Decodes the next frame. The flag tells that the file ended inside it,
    /// which only the first frame survives.
    pub fn next_frame(&mut self) -> Result<Option<(Frame, bool)>, String> {
        // Until a whole frame has been read, so that errors are final.
        if std::mem::replace(&mut self.finished, true) {
            return Ok(None);
        }
        let [w, h] = self.size;
        let mut pixels = vec![0; w * h * 4];
        let mut delay = Duration::ZERO;
        let mut incomplete = false;
        loop {
            let mut output = [JxlOutputBuffer::new(&mut pixels, h, w * 4)];
            let runner = Some(&mut self.runner as _);
            let event = self
                .decoder
                .process(&mut self.input, Some(&mut output), runner);
            match event.map_err(|e| e.to_string())? {
                Event::FrameHeader => {
                    let ms = self.decoder.frame_header().and_then(|f| f.duration);
                    let seconds = ms.unwrap_or(0.0) / 1000.0;
                    delay = Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX);
                }
                Event::FrameComplete { has_more_frames } => {
                    self.finished = !has_more_frames || self.plays.is_none();
                    break;
                }
                Event::Complete => return Ok(None),
                Event::BasicInfo => {}
                Event::NeedMoreInput { .. } => {
                    let runner = Some(&mut self.runner as _);
                    let drawn = !self.started && {
                        let drawn = self.decoder.flush_pixels(&mut output, runner);
                        drawn.map_err(|e| e.to_string())?
                    };
                    if !drawn {
                        return Err("unexpected end of file".into());
                    }
                    incomplete = true;
                    break;
                }
            }
        }
        self.started = true;
        if let Some(transform) = &self.to_srgb {
            let parts: Vec<_> = pixels.chunks_mut(1 << 20).map(Mutex::new).collect();
            let convert = |i: usize| {
                color::convert(&mut parts[i].lock().unwrap(), transform);
                Ok(())
            };
            let done = self.runner.run(parts.len(), &convert);
            done.map_err(|e| e.to_string())?;
        }
        if self.alpha {
            color::premultiply(&mut pixels);
        }
        let image =
            RgbaImage::from_raw(w as u32, h as u32, pixels).expect("the buffer matches the size");
        Ok(Some((Frame::new(image, delay), incomplete)))
    }
}
