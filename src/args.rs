//! The command line. Flags and their meaning follow nsxiv.

use crate::{bar::Style, bindings::Bindings, platform, view::Fit};
use std::{ffi::OsString, path::PathBuf, time::Duration};

const USAGE: &str = "\
usage: goz [-abcfHhiopqrtvZ0] [-A FPS] [-G GAMMA] [-g GEOMETRY] [-N NAME] [-n NUM]
           [-S DELAY] [-s MODE] [-z ZOOM] [-e WINDOW] FILE|DIRECTORY...
Files:   -i or '-' read paths from stdin    -r  search folders recursively
         -o  print marked paths at exit     -H  include hidden files
         -0  separate paths with NUL        -n  start at an image number
         --siblings[=no], --recursive[=no], --assume-files
Window:  -f  fullscreen   -b, --no-bar, --bar   -g WxH+X+Y   -N  app id
         -e  X11: open inside this window
View:    -s d|f|F|w|h  fit down, fit, fill, width, height
         -Z  100%   -z PERCENT   -G  gamma, -32 to 32
         --anti-alias[=no], --alpha-layer[=no]
Thumbs:  -t, --thumbnail[=no]  start with them   -p  keep none on disk
         -c  delete those of missing files, and exit
         --update-cache  make those of all files, and exit
         --cache-allow, --cache-deny DIR:*DIR...  only or never keep those
             of files in a folder; '*' includes the folders inside it
Playing: -S SECONDS  slideshow   -A  frames per second   -a, --no-animate
Default: --set-default, --unset-default  make goz the default image app, or
             undo that, and exit; given alone
Other:   --config FILE   -q  quiet   -h  help   -v  version
";

/// The help, without what Windows lacks.
fn usage() -> String {
    match USAGE.split_once("Default:") {
        Some((start, end)) if cfg!(windows) => {
            let start = start.replace("DIR:*DIR", "DIR;*DIR");
            start + &end[end.find("Other:").unwrap_or(0)..]
        }
        _ => USAGE.into(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub files: Vec<PathBuf>,
    pub stdin: bool,
    pub stdout: bool,
    pub null: bool,
    pub recursive: bool,
    pub hidden: bool,
    pub assume_files: bool,
    /// Whether one file brings the rest of its folder along.
    pub siblings: bool,
    /// Index of the first image to show.
    pub start: Option<usize>,
    pub fit: Fit,
    pub zoom: f64,
    pub anti_alias: bool,
    pub checkerboard: bool,
    pub gamma: i32,
    pub animate: bool,
    /// Replaces the delays in the file.
    pub frame_time: Option<Duration>,
    pub slideshow: Option<Duration>,
    pub fullscreen: bool,
    pub bar: bool,
    pub geometry: Geometry,
    pub name: String,
    pub quiet: bool,
    pub thumbnails: bool,
    /// Leave no thumbnails on disk.
    pub private: bool,
    pub clean_cache: bool,
    pub update_cache: bool,
    /// Folders to keep thumbnails of, or not to. See `platform::SEPARATOR`.
    pub cache_rules: Vec<u8>,
    pub cache_deny: bool,
    /// The settings file, if not the usual one, and what is wrong in it.
    pub config: Option<PathBuf>,
    pub problems: Vec<String>,
    /// The X11 window to open in.
    pub embed: Option<u32>,
    // What only the settings file can change.
    pub style: Style,
    /// A font family.
    pub font: Option<String>,
    /// The delay of a slideshow, unless given with it.
    pub delay: Duration,
    /// See `Grid`.
    pub level: isize,
    pub keys: Bindings,
}

impl Options {
    /// Those in effect without any settings or flags.
    pub fn usual() -> Self {
        Options {
            siblings: true,
            zoom: 1.0,
            anti_alias: true,
            checkerboard: true,
            animate: true,
            bar: true,
            name: "goz".into(),
            delay: Duration::from_secs(5),
            ..Default::default()
        }
    }

    /// What follows each path in a pipe.
    pub fn end(&self) -> u8 {
        if self.null { 0 } else { b'\n' }
    }
}

/// Size, and distance from the left and top, or from the right and bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub size: [Option<u32>; 2],
    pub place: [Option<Offset>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offset {
    Start(i32),
    End(i32),
}

/// Why not to start: an exit code and a text.
pub type Stop = (u8, String);

enum Value {
    Never,
    /// Only `--flag=no`.
    Optional,
    Required,
}
use Value::{Never, Optional, Required};

const FLAGS: &[(&str, u8, Value)] = &[
    ("alpha-layer", 0, Optional),
    ("animate", b'a', Never),
    ("anti-alias", 0, Optional),
    ("assume-files", 0, Never),
    ("bar", 0, Never),
    ("cache-allow", 0, Required),
    ("cache-deny", 0, Required),
    ("class", 0, Required),
    ("clean-cache", b'c', Never),
    ("config", 0, Required),
    ("embed", b'e', Required),
    ("framerate", b'A', Required),
    ("fullscreen", b'f', Never),
    ("gamma", b'G', Required),
    ("geometry", b'g', Required),
    ("help", b'h', Never),
    ("hidden", b'H', Optional),
    ("name", b'N', Required),
    ("no-animate", 0, Never),
    ("no-bar", b'b', Never),
    ("null", b'0', Never),
    ("private", b'p', Never),
    ("quiet", b'q', Never),
    ("recursive", b'r', Optional),
    ("scale-mode", b's', Required),
    ("set-default", 0, Never),
    ("siblings", 0, Optional),
    ("ss-delay", b'S', Required),
    ("start-at", b'n', Required),
    ("stdin", b'i', Never),
    ("stdout", b'o', Never),
    ("thumbnail", b't', Optional),
    ("unset-default", 0, Never),
    ("update-cache", 0, Never),
    ("version", b'v', Never),
    ("zoom", b'z', Required),
    ("zoom-100", b'Z', Never),
];

/// Applies the command line to earlier settings.
pub fn parse(args: impl IntoIterator<Item = OsString>, mut o: Options) -> Result<Options, Stop> {
    let mut siblings = None;
    let mut args = args.into_iter();
    let mut only_files = false;
    while let Some(arg) = args.next() {
        let bytes = arg.as_encoded_bytes();
        if bytes == b"-" {
            o.stdin = true;
        } else if only_files || !bytes.starts_with(b"-") {
            o.files.push(arg.into());
        } else if bytes == b"--" {
            only_files = true;
        } else if let Some(long) = bytes.strip_prefix(b"--") {
            let mut parts = long.splitn(2, |&b| b == b'=');
            let name = parts.next().unwrap_or_default();
            let mut value = parts.next().map(<[u8]>::to_vec);
            let shown = format!("--{}", String::from_utf8_lossy(name));
            let flag = FLAGS.iter().find(|f| f.0.as_bytes() == name);
            let (name, _, takes) = flag.ok_or_else(|| bad(format!("unknown option {shown}")))?;
            match takes {
                Never if value.is_some() => return Err(bad(format!("{shown} takes no value"))),
                Required if value.is_none() => {
                    value = args.next().map(OsString::into_encoded_bytes)
                }
                _ => {}
            }
            apply(&mut o, &mut siblings, name, &shown, takes, value)?;
        } else {
            let mut group = &bytes[1..];
            while let [letter, rest @ ..] = group {
                group = rest;
                let shown = format!("-{}", letter.escape_ascii());
                let flag = FLAGS.iter().find(|f| f.1 == *letter);
                let (name, _, takes) =
                    flag.ok_or_else(|| bad(format!("unknown option {shown}")))?;
                let value = match takes {
                    Required if rest.is_empty() => args.next().map(OsString::into_encoded_bytes),
                    Required => Some(std::mem::take(&mut group).to_vec()),
                    _ => None,
                };
                apply(&mut o, &mut siblings, name, &shown, takes, value)?;
            }
        }
    }
    // These name exactly the files that are wanted.
    let exact = o.stdin || o.stdout || o.start.is_some();
    o.siblings = siblings.unwrap_or(o.siblings && !exact);
    let only_clean = o.clean_cache && !o.update_cache;
    if o.files.is_empty() && !o.stdin && !only_clean {
        return Err((1, usage()));
    }
    Ok(o)
}

fn bad(message: String) -> Stop {
    (2, format!("goz: {message}\nTry 'goz -h' for help.\n"))
}

fn apply(
    o: &mut Options,
    siblings: &mut Option<bool>,
    name: &str,
    shown: &str,
    takes: &Value,
    value: Option<Vec<u8>>,
) -> Result<(), Stop> {
    let text = String::from_utf8_lossy(value.as_deref().unwrap_or_default());
    let invalid = || bad(format!("invalid value for {shown}: {text}"));
    let on = match (takes, &value) {
        (Required, None) => return Err(bad(format!("{shown} needs a value"))),
        (Optional, Some(v)) if v != b"no" => return Err(invalid()),
        (Optional, value) => value.is_none(),
        _ => true,
    };
    match name {
        "alpha-layer" => o.checkerboard = on,
        "animate" => o.animate = true,
        "anti-alias" => o.anti_alias = on,
        "assume-files" => o.assume_files = true,
        "bar" => o.bar = true,
        "cache-allow" | "cache-deny" => {
            o.cache_deny = name == "cache-deny";
            o.cache_rules = value.clone().unwrap_or_default();
        }
        "clean-cache" => o.clean_cache = true,
        "config" => o.config = value.clone().map(platform::path),
        "embed" => {
            let (text, base) = text.strip_prefix("0x").map_or((&*text, 10), |t| (t, 16));
            o.embed = Some(u32::from_str_radix(text, base).map_err(|_| invalid())?);
        }
        "class" | "name" => o.name = text.into(),
        "framerate" => {
            let fps: u32 = text.parse().map_err(|_| invalid())?;
            o.animate = fps > 0;
            o.frame_time = (fps > 0).then(|| Duration::from_secs(1) / fps);
        }
        "fullscreen" => o.fullscreen = true,
        "gamma" => o.gamma = text.parse::<i32>().map_err(|_| invalid())?.clamp(-32, 32),
        "geometry" => {
            let size = o.geometry.size;
            o.geometry = geometry(&text).ok_or_else(invalid)?;
            // The size may come from the settings.
            o.geometry.size = [0, 1].map(|i| o.geometry.size[i].or(size[i]));
        }
        "help" => return Err((0, usage())),
        "hidden" => o.hidden = on,
        "no-animate" => o.animate = false,
        "no-bar" => o.bar = false,
        "null" => o.null = true,
        "private" => o.private = true,
        "quiet" => o.quiet = true,
        "recursive" => o.recursive = on,
        "scale-mode" => {
            o.fit = match &*text {
                "d" => Fit::Down,
                "f" => Fit::Whole,
                "F" => Fit::Fill,
                "w" => Fit::Width,
                "h" => Fit::Height,
                _ => return Err(invalid()),
            }
        }
        // `main` handles these when they are alone.
        "set-default" | "unset-default" => {
            return Err(bad(format!("{shown} goes without other arguments")));
        }
        "siblings" => *siblings = Some(on),
        "ss-delay" => o.slideshow = Some(seconds(&text).ok_or_else(invalid)?),
        "start-at" => {
            let number: usize = text.parse().map_err(|_| invalid())?;
            o.start = Some(number.checked_sub(1).ok_or_else(invalid)?);
        }
        "stdin" => o.stdin = true,
        "stdout" => o.stdout = true,
        "thumbnail" => o.thumbnails = on,
        "update-cache" => o.update_cache = true,
        "version" => return Err((0, concat!("goz ", env!("CARGO_PKG_VERSION"), "\n").into())),
        "zoom" => {
            let percent: u32 = text.parse().map_err(|_| invalid())?;
            if percent == 0 {
                return Err(invalid());
            }
            (o.fit, o.zoom) = (Fit::Free, f64::from(percent) / 100.0);
        }
        // The last one, "zoom-100".
        _ => (o.fit, o.zoom) = (Fit::Free, 1.0),
    }
    Ok(())
}

/// A delay that makes sense.
pub fn seconds(text: &str) -> Option<Duration> {
    let number = text.parse().ok();
    let sane = number.filter(|n| (0.001..=f64::from(u32::MAX)).contains(n));
    sane.map(Duration::from_secs_f64)
}

/// Reads X's `WIDTHxHEIGHT+X+Y`, where every part is optional.
pub fn geometry(text: &str) -> Option<Geometry> {
    let mut g = Geometry::default();
    let at = text.find(['+', '-']).unwrap_or(text.len());
    let (size, mut place) = text.split_at(at);
    if !size.is_empty() {
        let (w, h) = size.split_once('x').unwrap_or((size, ""));
        for (side, text) in g.size.iter_mut().zip([w, h]) {
            if !text.is_empty() {
                // X11 counts windows in 16 bits.
                *side = Some(text.parse().ok().filter(|n| (1..=65_535).contains(n))?);
            }
        }
    }
    for offset in &mut g.place {
        if place.is_empty() {
            break;
        }
        let (sign, rest) = place.split_at(1);
        // A second sign belongs to the number, as in `+-5`.
        let end = rest
            .get(1..)?
            .find(['+', '-'])
            .map_or(rest.len(), |i| i + 1);
        let number: i32 = rest[..end].parse().ok()?;
        *offset = Some(match sign {
            "-" => Offset::End(number),
            _ => Offset::Start(number),
        });
        place = &rest[end..];
    }
    (place.is_empty() && !text.is_empty()).then_some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn try_parse(line: &str) -> Result<Options, Stop> {
        parse(
            line.split_whitespace().map(OsString::from),
            Options::usual(),
        )
    }

    fn ok(line: &str) -> Options {
        try_parse(line).unwrap_or_else(|e| panic!("{line}: {e:?}"))
    }

    #[test]
    fn groups_values_and_operands() {
        let o = ok("-0io a -S2.5 -n 3 b");
        assert!(o.null && o.stdin && o.stdout);
        assert_eq!(o.files, ["a", "b"].map(PathBuf::from));
        assert_eq!(o.slideshow, Some(Duration::from_millis(2500)));
        assert_eq!(o.start, Some(2));
        assert_eq!(ok("-fz50 a"), ok("--fullscreen --zoom=50 a"));
        assert_eq!(ok("--zoom 50 -f a"), ok("-z 50 --fullscreen a"));
        assert_eq!(ok("-- -f").files, [PathBuf::from("-f")]);
        assert_eq!(ok("-G -3 a").gamma, -3);
    }

    #[test]
    fn later_flags_win() {
        assert!(ok("-b --bar a").bar && !ok("--bar -b a").bar);
        assert!(!ok("--anti-alias=no a").anti_alias);
        assert!(ok("--anti-alias=no --anti-alias a").anti_alias);
        assert!(!ok("--alpha-layer=no a").checkerboard);
        assert!(!ok("-A 0 a").animate && ok("--no-animate -a a").animate);
        assert_eq!(ok("-A 20 a").frame_time, Some(Duration::from_millis(50)));
        assert_eq!((ok("-sF a").fit, ok("-Z a").fit), (Fit::Fill, Fit::Free));
    }

    #[test]
    fn thumbnail_flags() {
        assert!(ok("-0iot").thumbnails && !ok("-t --thumbnail=no a").thumbnails);
        assert!(ok("-c").clean_cache && ok("-cp --update-cache a").update_cache);
        assert_eq!(try_parse("-c --update-cache").unwrap_err().0, 1);
        let o = ok("--cache-allow x --cache-deny=*/y:z a");
        assert_eq!((o.cache_deny, &*o.cache_rules), (true, &b"*/y:z"[..]));
        assert!(!ok("--cache-deny x --cache-allow y a").cache_deny);
    }

    #[test]
    fn flags_count_for_more_than_settings() {
        let settings = Options {
            bar: false,
            fit: Fit::Fill,
            siblings: false,
            geometry: geometry("8x7").unwrap(),
            ..Options::usual()
        };
        let with = |line: &str| {
            let args = line.split(' ').map(OsString::from);
            parse(args, settings.clone()).unwrap()
        };
        let o = with("a");
        assert!(!o.bar && o.fit == Fit::Fill && !o.siblings);
        let o = with("--bar -s w --siblings -g 9+5+6 a");
        assert!(o.bar && o.fit == Fit::Width && o.siblings);
        assert_eq!(o.geometry.size, [Some(9), Some(7)]);
        assert_eq!(ok("--config f a").config, Some("f".into()));
        assert_eq!(
            (ok("-e 0x1F a").embed, ok("-e7 a").embed),
            (Some(31), Some(7))
        );
    }

    #[test]
    fn siblings_only_for_plain_use() {
        assert!(ok("a").siblings);
        for line in ["-o a", "-i a", "-", "-n 1 a", "--siblings=no a"] {
            assert!(!ok(line).siblings, "{line}");
        }
        assert!(ok("-o --siblings a").siblings);
    }

    #[test]
    fn odd_file_names_pass_through() {
        for name in [&b"a\nb"[..], b" ", b"\xFF\xFE.png", "ğ ı.png".as_bytes()] {
            let name = platform::path(name.to_vec()).into_os_string();
            let o = parse([name.clone()], Options::usual()).unwrap();
            assert_eq!(o.files, [PathBuf::from(name)]);
        }
        let flag = platform::path(b"-\xFF".to_vec());
        assert_eq!(parse([flag.into()], Options::usual()).unwrap_err().0, 2);
    }

    #[test]
    fn exit_codes() {
        for (line, code) in [
            ("-h", 0),
            ("--version", 0),
            ("", 1),
            ("-b", 1),
            ("-x a", 2),
            ("--nope a", 2),
            ("-n 0 a", 2),
            ("-S 0 a", 2),
            ("-S nan a", 2),
            ("-S inf a", 2),
            ("-z", 2),
            ("--bar=no a", 2),
            ("--siblings=yes a", 2),
            ("-g 0x5 a", 2),
            ("-e x a", 2),
            ("--config", 2),
            ("--set-default a", 2),
            ("-t --unset-default", 2),
        ] {
            assert_eq!(try_parse(line).unwrap_err().0, code, "{line}");
        }
    }

    #[test]
    fn reads_geometry() {
        use Offset::*;
        for (text, size, place) in [
            ("800x600", [Some(800), Some(600)], [None; 2]),
            ("800", [Some(800), None], [None; 2]),
            (
                "x600+1-2",
                [None, Some(600)],
                [Some(Start(1)), Some(End(2))],
            ),
            ("+-5+6", [None; 2], [Some(Start(-5)), Some(Start(6))]),
        ] {
            assert_eq!(geometry(text), Some(Geometry { size, place }), "{text}");
        }
        for text in ["", "ax5", "0x5", "65536x5", "5x5+", "1x1+1+1+1", "+é"] {
            assert_eq!(geometry(text), None, "{text}");
        }
    }
}
