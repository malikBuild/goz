//! The settings file. It is TOML, of which only the parts needed are read.

use crate::{
    args::{Options, Stop, geometry, seconds},
    grid,
    scan::home,
    thumbs::Thumbs,
    view::Fit,
};
use std::{fs, io::ErrorKind, path::PathBuf};

/// The defaults, changed by the file given or else by the usual one.
pub fn load(given: Option<PathBuf>) -> Result<Options, Stop> {
    let mut o = Options::usual();
    let usual = || Some(home("XDG_CONFIG_HOME", ".config")?.join("goz/config.toml"));
    let Some(file) = given.clone().or_else(usual) else {
        return Ok(o);
    };
    match (fs::read(&file), given) {
        (Ok(text), _) => o.problems = read(&mut o, &String::from_utf8_lossy(&text)),
        (Err(e), None) if e.kind() == ErrorKind::NotFound => {}
        (Err(e), None) => o.problems = vec![format!("{}: {e}", file.display())],
        (Err(e), _) => return Err((2, format!("goz: {}: {e}\n", file.display()))),
    }
    Ok(o)
}

/// Applies the settings in a file. Returns the lines that make no sense.
fn read(o: &mut Options, text: &str) -> Vec<String> {
    let mut section = String::new();
    let mut apply = |line: &str| {
        if let Some(rest) = line.strip_prefix('[') {
            section.clear();
            let (name, rest) = rest.split_once(']')?;
            section.push_str(name.trim());
            return end(rest);
        }
        let (key, _, rest) = word(line)?;
        let (value, quoted, rest) = word(rest.trim_start().strip_prefix('=')?.trim_start())?;
        end(rest)?;
        if !quoted && value.parse::<bool>().is_err() && value.parse::<f64>().is_err() {
            return None;
        }
        set(o, &section, key, value)
    };
    let lines = (1..).zip(text.lines().map(str::trim));
    let bad = lines.filter(|(_, line)| end(line).or_else(|| apply(line)).is_none());
    bad.map(|(i, line)| format!("settings, line {i}: unknown name or bad value: {line}"))
        .collect()
}

/// Accepts nothing but a comment.
fn end(rest: &str) -> Option<()> {
    let rest = rest.trim_start();
    (rest.is_empty() || rest.starts_with('#')).then_some(())
}

/// Splits off a word, and tells whether it is quoted.
fn word(text: &str) -> Option<(&str, bool, &str)> {
    if let Some(text) = text.strip_prefix('"') {
        let (word, rest) = text.split_once('"')?;
        return (!word.contains('\\')).then_some((word, true, rest));
    }
    let is_end = |c: char| c.is_whitespace() || "=#".contains(c);
    let (word, rest) = text.split_at(text.find(is_end).unwrap_or(text.len()));
    (!word.is_empty()).then_some((word, false, rest))
}

fn color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    let hex = hex.bytes().all(|b| b.is_ascii_hexdigit()).then_some(hex)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// Changes one setting. `None` if there is none like it, or not for this value.
fn set(o: &mut Options, section: &str, key: &str, value: &str) -> Option<()> {
    let switch = || value.parse().ok();
    match (section, key) {
        ("window", "background") => o.style.background = color(value)?,
        ("window", "foreground") => o.style.foreground = color(value)?,
        ("window", "fullscreen") => o.fullscreen = switch()?,
        ("window", "size") => o.geometry.size = geometry(value)?.size,
        ("bar", "visible") => o.bar = switch()?,
        ("bar", "font") => o.font = Some(value.into()),
        ("bar", "font-size") => {
            let size = value.parse().ok();
            o.style.size = size.filter(|size| (6.0..=72.0).contains(size))?;
        }
        ("bar", "background") => o.style.bar = color(value)?,
        ("bar", "foreground") => o.style.text = color(value)?,
        ("mark", "foreground") => o.style.mark = color(value)?,
        ("view", "fit") => {
            o.fit = match value {
                "down" => Fit::Down,
                "whole" => Fit::Whole,
                "fill" => Fit::Fill,
                "width" => Fit::Width,
                "height" => Fit::Height,
                _ => return None,
            }
        }
        ("view", "anti-alias") => o.anti_alias = switch()?,
        ("view", "checkerboard") => o.checkerboard = switch()?,
        ("view", "animate") => o.animate = switch()?,
        ("view", "siblings") => o.siblings = switch()?,
        ("view", "recursive") => o.recursive = switch()?,
        ("view", "slideshow-delay") => o.delay = seconds(value)?,
        ("thumbnails", "size") => o.level = grid::level(value.parse().ok()?)?,
        ("thumbnails", "cache-allow" | "cache-deny") => {
            let mut new = o.clone();
            new.cache_deny = key == "cache-deny";
            new.cache_rules = value.into();
            Thumbs::new(None, &new).ok()?;
            *o = new;
        }
        _ => o.keys.bind(section, key, value)?,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn options(text: &str) -> (Options, Vec<String>) {
        let mut o = Options::usual();
        let problems = read(&mut o, text);
        (o, problems)
    }

    #[test]
    fn reads_every_setting() {
        let (o, problems) = options(
            r##"
            # A comment
            [window]
            background = "#102030" # another
            foreground = "#ffFFff"
            fullscreen = true
            size = "800x600"
            [bar]
            visible = false
            font = "A Font, #1"
            font-size = 18.5
            background = "#000000"
            foreground = "#ffffff"
            [ mark ]
            foreground = "#ff0000"
            [view]
            fit = "width"
            anti-alias = false
            checkerboard = false
            animate = false
            siblings = false
            recursive = true
            slideshow-delay = 2.5
            [thumbnails]
            size = 256
            cache-deny = "*/"
            [keys.image]
            "C-[" = "next"
            Delete="none"
            [keys.thumbnail]
            x = "remove"
            [mouse]
            wheel-up = "previous"
            "##,
        );
        assert_eq!(problems, [""; 0]);
        assert_eq!(o.style.background, [16, 32, 48]);
        assert_eq!((o.style.size, o.level), (18.5, 1));
        assert_eq!(o.font.as_deref(), Some("A Font, #1"));
        assert_eq!((o.fit, o.delay), (Fit::Width, Duration::from_millis(2500)));
        assert_eq!(o.geometry.size, [Some(800), Some(600)]);
        assert!(o.fullscreen && o.cache_deny && o.recursive);
        assert!(!(o.bar || o.anti_alias || o.checkerboard || o.animate || o.siblings));
        assert_eq!(o.keys.find("keys.image", "C-["), Some("next"));
        assert_eq!(o.keys.find("keys.thumbnail", "x"), Some("remove"));
        assert_eq!(o.keys.find("mouse", "wheel-up"), Some("previous"));
    }

    #[test]
    fn a_bad_line_is_named_and_the_others_count() {
        for line in [
            "nonsense",
            "= 1",
            "visible",
            "visible =",
            "visible = yes",
            "visible = 1",
            "visible = true false",
            "font = \"open",
            "font = 'a'",
            "font = \"\"\"long\"\"\"",
            "font = \"tab\\t\"",
            "font = [\"a\"]",
            "font = { a = 1 }",
            "font-size = 0",
            "font-size = nan",
            "font-size = 1_000",
            "background = \"red\"",
            "background = \"#+12345\"",
            "background = \"#ağaa\"",
            "bar.font = \"a\"",
            "[bar",
            "[bar] font-size = 1",
        ] {
            let text = format!("[bar]\nfont-size = 20\n{line}\n[view]\nfit = \"fill\"");
            let (o, problems) = options(&text);
            assert_eq!((o.style.size, o.fit), (20.0, Fit::Fill), "{line}");
            assert_eq!(problems.len(), 1, "{line}");
            assert!(problems[0].contains(" 3: "), "{problems:?}");
        }
        for text in ["font-size = 20", "[nope]\na = 1", "[[bar]]"] {
            assert_eq!(options(text).1.len(), 1, "{text}");
        }
        let (o, problems) = options("[thumbnails]\ncache-deny = \"/no/such/folder\"");
        assert!(o.cache_rules.is_empty() && problems.len() == 1);
        assert!(options("").1.is_empty());
    }

    #[test]
    fn a_missing_file_matters_only_if_named() {
        assert_eq!(load(Some("/no/such/file".into())).unwrap_err().0, 2);
    }
}
