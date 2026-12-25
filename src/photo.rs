//! What a camera noted in a file, from its Exif data.

use crate::decode::guard;
use exif::{Error, Exif, In, Reader, Tag, Value};
use std::io::{BufRead, Seek};

/// Labels and values, ready to show.
pub type Notes = Vec<(&'static str, String)>;

/// Finds the notes in a file of any format but JPEG XL.
pub fn in_file(file: &mut (impl BufRead + Seek)) -> Notes {
    notes(|reader| reader.read_from_container(file))
}

pub fn in_block(exif: Vec<u8>) -> Notes {
    notes(|reader| reader.read_raw(exif))
}

/// Damaged data counts as far as it can be read.
fn notes(read: impl FnOnce(&Reader) -> Result<Exif, Error>) -> Notes {
    let mut reader = Reader::new();
    reader.continue_on_error(true);
    let exif = guard(|| {
        let exif = read(&reader).or_else(|e| e.distill_partial_result(|_| ()));
        exif.map_err(|e| e.to_string())
    });
    let Ok(exif) = exif else { return Vec::new() };
    let known = [
        ("Camera", Tag::Model),
        ("Lens", Tag::LensModel),
        ("Taken", Tag::DateTimeOriginal),
        ("Exposure", Tag::ExposureTime),
        ("Aperture", Tag::FNumber),
        ("ISO", Tag::PhotographicSensitivity),
        ("Focal length", Tag::FocalLength),
    ];
    let known = known.into_iter().filter_map(|(label, tag)| {
        let text = describe(tag, &exif.get_field(tag, In::PRIMARY)?.value)?;
        Some((label, text))
    });
    known.collect()
}

fn describe(tag: Tag, value: &Value) -> Option<String> {
    let number = match value {
        Value::Ascii(parts) => {
            let text = String::from_utf8_lossy(parts.first()?);
            let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            let text: String = text.chars().take(80).collect();
            // Blanks, dashes and zeros stand for what the camera did not know.
            let known = text.contains(|c: char| c.is_alphanumeric() && c != '0');
            let text = match text.split_at_checked(10) {
                Some((day, time)) if tag == Tag::DateTimeOriginal => day.replace(':', "-") + time,
                _ => text,
            };
            return known.then_some(text);
        }
        Value::Rational(parts) => parts.first()?.to_f64(),
        _ => value.get_uint(0)?.into(),
    };
    // One decimal, if it is not zero.
    let short = (number * 10.0).round() / 10.0;
    let sane = number.is_finite() && number > 0.0;
    sane.then(|| match tag {
        Tag::ExposureTime if number < 0.3 => format!("1/{:.0} s", 1.0 / number),
        Tag::ExposureTime => format!("{short} s"),
        Tag::FNumber => format!("f/{short}"),
        Tag::FocalLength => format!("{short} mm"),
        _ => short.to_string(),
    })
}

/// A block with these text and fraction fields, and an ISO of 200.
#[cfg(test)]
pub fn block(texts: &[(Tag, &str)], fractions: &[(Tag, u32, u32)]) -> Vec<u8> {
    use exif::{Field, Rational, experimental::Writer};
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let texts = texts
        .iter()
        .map(|(tag, text)| field(*tag, Value::Ascii(vec![text.as_bytes().to_vec()])));
    let fractions = fractions.iter().map(|&(tag, num, denom)| {
        let value = Value::Rational(vec![Rational { num, denom }]);
        field(tag, value)
    });
    let iso = field(Tag::PhotographicSensitivity, Value::Short(vec![200]));
    let fields: Vec<_> = texts.chain(fractions).chain([iso]).collect();
    let mut writer = Writer::new();
    fields.iter().for_each(|field| writer.push_field(field));
    let mut bytes = std::io::Cursor::new(Vec::new());
    writer.write(&mut bytes, false).unwrap();
    bytes.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_values_like_a_camera() {
        for (tag, num, denom, expected) in [
            (Tag::ExposureTime, 1, 250, "1/250 s"),
            (Tag::ExposureTime, 10, 1250, "1/125 s"),
            (Tag::ExposureTime, 3, 10, "0.3 s"),
            (Tag::ExposureTime, 30, 1, "30 s"),
            (Tag::FNumber, 28, 10, "f/2.8"),
            (Tag::FNumber, 8, 1, "f/8"),
            (Tag::FocalLength, 195, 100, "2 mm"),
        ] {
            let value = Value::Rational(vec![exif::Rational { num, denom }]);
            assert_eq!(describe(tag, &value).as_deref(), Some(expected));
        }
    }

    #[test]
    fn describes_a_photo() {
        let texts = [
            (Tag::Model, "Örnek K-1 \0"),
            (Tag::LensModel, "50mm F1.8"),
            (Tag::DateTimeOriginal, "2026:12:25 09:30:00"),
            (Tag::GPSDateStamp, "2026:12:24"),
        ];
        let fractions = [
            (Tag::ExposureTime, 10, 2500),
            (Tag::FNumber, 28, 10),
            (Tag::FocalLength, 50, 1),
            (Tag::GPSAltitude, 77, 1),
        ];
        let found = in_block(block(&texts, &fractions));
        let expected = [
            ("Camera", "Örnek K-1"),
            ("Lens", "50mm F1.8"),
            ("Taken", "2026-12-25 09:30:00"),
            ("Exposure", "1/250 s"),
            ("Aperture", "f/2.8"),
            ("ISO", "200"),
            ("Focal length", "50 mm"),
        ];
        assert_eq!(found, expected.map(|(label, value)| (label, value.into())));
    }

    #[test]
    fn leaves_out_what_makes_no_sense() {
        let texts = [
            (Tag::Model, "Nikon Z"),
            (Tag::LensModel, "---- \0"),
            (Tag::DateTimeOriginal, "0000:00:00 00:00:00"),
        ];
        let fractions = [(Tag::ExposureTime, 1, 0), (Tag::FNumber, 0, 10)];
        let good = block(&texts, &fractions);
        let expected = [("Camera", "Nikon Z".into()), ("ISO", "200".into())];
        assert_eq!(in_block(good.clone()), expected);
        for bad in [&b""[..], b"II*\0", b"Exif\0\0nonsense", &[0xFF; 99]] {
            assert!(in_block(bad.into()).is_empty());
        }
        // Whatever the damage, there is an answer.
        for i in 0..good.len() {
            in_block(good[..i].into());
            let mut bytes = good.clone();
            bytes[i] ^= 0xFF;
            in_block(bytes);
        }
    }
}
