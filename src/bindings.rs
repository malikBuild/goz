//! What each key and mouse button does, and the names of keys.

use winit::keyboard::{Key, NamedKey};
use xkeysym::Keysym;

/// A name from `ACTIONS`, or nothing for "none".
pub type Action = &'static str;

/// The sections of the settings file.
pub const IMAGE: &str = "keys.image";
pub const THUMBS: &str = "keys.thumbnail";
pub const MOUSE: &str = "mouse";

/// Names, the mode if it is only one, default keys, and what the help says.
/// `keys` and `thumbmode` act on the names.
const ACTIONS: &[(Action, &str, &str, &str)] = &[
    ("next", IMAGE, "n space", "Next image"),
    ("previous", IMAGE, "p BackSpace", "Previous image"),
    ("next-10", IMAGE, "]", "10 images forward"),
    ("previous-10", IMAGE, "[", "10 images back"),
    ("first", "", "g", "First file"),
    ("last", "", "G", "Last file, or by number"),
    ("last-viewed", IMAGE, "C-6", "Image viewed before"),
    ("switch-mode", "", "Return", "Thumbnails or image"),
    ("left", "", "h Left", "Left"),
    ("down", "", "j Down", "Down"),
    ("up", "", "k Up", "Up"),
    ("right", "", "l Right", "Right"),
    ("screen-left", IMAGE, "C-h C-Left", "One screen left"),
    ("screen-down", "", "C-j C-Down", "One screen down"),
    ("screen-up", "", "C-k C-Up", "One screen up"),
    ("screen-right", IMAGE, "C-l C-Right", "One screen right"),
    ("edge-left", IMAGE, "H", "Left edge"),
    ("edge-down", IMAGE, "J", "Bottom edge"),
    ("edge-up", IMAGE, "K", "Top edge"),
    ("edge-right", IMAGE, "L", "Right edge"),
    ("center", IMAGE, "z", "Centre"),
    ("zoom-in", "", "+", "Larger"),
    ("zoom-out", "", "-", "Smaller"),
    ("zoom-100", IMAGE, "=", "100%, or by number"),
    ("fit-down", IMAGE, "w", "Shrink to fit"),
    ("fit-whole", IMAGE, "W", "Fit"),
    ("fit-fill", IMAGE, "F", "Fill the window"),
    ("fit-width", IMAGE, "e", "Fit the width"),
    ("fit-height", IMAGE, "E", "Fit the height"),
    ("turn-left", IMAGE, "<", "Turn left"),
    ("turn-right", IMAGE, ">", "Turn right"),
    ("turn-around", IMAGE, "?", "Turn around"),
    ("mirror", IMAGE, "|", "Flip sideways"),
    ("flip", IMAGE, "_", "Flip upside down"),
    ("mark", "", "m", "Mark or unmark"),
    ("mark-range", "", "M", "Same since the last mark"),
    ("invert-marks", "", "C-m", "Invert marks"),
    ("clear-marks", "", "C-u", "Clear marks"),
    ("next-marked", "", "N", "Next marked file"),
    ("previous-marked", "", "P", "Previous marked file"),
    ("reload", "", "r", "Reload"),
    ("reload-all", THUMBS, "R", "Reload all"),
    ("remove", "", "D", "Take off the list"),
    ("recursive", "", "C-r", "With or without subfolders"),
    ("play", IMAGE, "C-a C-space", "Play or stop"),
    ("next-frame", IMAGE, "C-n", "Next frame"),
    ("previous-frame", IMAGE, "C-p", "Previous frame"),
    ("slideshow", IMAGE, "s", "Slideshow"),
    ("gamma-down", "", "{", "Less gamma"),
    ("gamma-up", "", "}", "More gamma"),
    ("gamma-reset", "", "C-g", "Normal gamma"),
    ("brightness-down", "", "C-[", "Darker"),
    ("brightness-up", "", "C-]", "Brighter"),
    ("contrast-down", "", "(", "Less contrast"),
    ("contrast-up", "", ")", "More contrast"),
    ("anti-alias", IMAGE, "a", "Smooth scaling"),
    ("checkerboard", IMAGE, "A", "Checkerboard"),
    ("info", IMAGE, "i", "File and photo details"),
    ("fullscreen", "", "f", "Fullscreen"),
    ("bar", "", "b", "Status bar"),
    #[cfg(unix)]
    ("key-handler", "", "C-x", "Next key to key-handler"),
    ("help", "", "F1", "This help"),
    ("quit", "", "q", "Quit"),
    ("pick-and-quit", "", "Q", "Quit, -o prints this file"),
];

const BUTTONS: &str = "left middle right back forward wheel-up wheel-down";

/// What the settings change: the section, the key or button, and the action.
/// Characters stand for themselves, as in `C-[`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bindings(Vec<(String, String, Action)>);

impl Bindings {
    pub fn find(&self, section: &str, name: &str) -> Option<Action> {
        let changed = self.0.iter().rfind(|b| b.0 == section && b.1 == name);
        changed.map(|b| b.2).or_else(|| {
            let usual = |a: &&(_, &str, &str, _)| {
                section != MOUSE && fits(a.1, section) && a.2.split(' ').any(|key| key == name)
            };
            ACTIONS.iter().find(usual).map(|a| a.0)
        })
    }

    /// Changes what a key or button does. `None` if there is no such thing.
    pub fn bind(&mut self, section: &str, name: &str, action: &str) -> Option<()> {
        let mut plain = name;
        for prefix in PREFIXES {
            plain = plain.strip_prefix(prefix).unwrap_or(plain);
        }
        let known = match section {
            MOUSE => BUTTONS.split(' ').any(|button| button == plain),
            // Shift changes the character itself, and digits are the count.
            IMAGE | THUMBS if plain.chars().count() == 1 => {
                !name.contains("S-") && name.parse::<u8>().is_err()
            }
            IMAGE | THUMBS => is_symbol(plain),
            _ => false,
        };
        let found = |a: &&(Action, &str, _, _)| a.0 == action && fits(a.1, section);
        let action = match action {
            "none" => "",
            _ => ACTIONS.iter().find(found)?.0,
        };
        known.then(|| self.0.push((section.into(), name.into(), action)))
    }

    /// The keys of each action that has any, and what it does.
    pub fn help(&self, section: &str) -> Vec<[String; 2]> {
        let lines = ACTIONS.iter().map(|(action, _, keys, about)| {
            let changed = self.0.iter().filter(|b| b.0 == section).map(|b| &*b.1);
            let mut keys: Vec<_> = keys.split(' ').chain(changed).collect();
            keys.retain(|key| self.find(section, key) == Some(action));
            [keys.join("  "), about.to_string()]
        });
        lines.filter(|[keys, _]| !keys.is_empty()).collect()
    }
}

/// Whether an action of one mode, or of both, can be used in a section.
fn fits(only: &str, section: &str) -> bool {
    only.is_empty() || section == MOUSE || only == section
}

const PREFIXES: [&str; 3] = ["C-", "M-", "S-"];

/// The name in X, as `XKeysymToString` gives it.
fn symbol(key: Keysym) -> Option<String> {
    match key.name() {
        Some(name) => Some(name.replacen("XK_", "", 1)),
        // Other characters are numbered as in Unicode.
        None => (key.raw() >> 24 == 1).then(|| format!("U{:04X}", key.raw() & 0xFF_FFFF)),
    }
}

/// Whether X has a key of this name that is not a character.
fn is_symbol(name: &str) -> bool {
    let mut keys = (0xFE00..=0xFFFF).filter_map(|key| symbol(Keysym::new(key)));
    name == "space" || keys.any(|known| known == name)
}

/// Adds Control, Alt and Shift, in the notation of nsxiv.
pub fn with_mods(mods: [bool; 3], name: &str) -> String {
    let mods = PREFIXES.into_iter().zip(mods);
    let held = mods.filter_map(|(prefix, held)| held.then_some(prefix));
    held.chain([name]).collect()
}

/// The name that scripts get: `C-bracketleft` in place of `C-[`.
#[cfg(any(unix, test))]
pub fn x_name(name: &str) -> String {
    let c = name.chars().next_back().unwrap_or_default();
    match name.strip_suffix(c) {
        Some(mods) if mods.is_empty() || mods.ends_with('-') => {
            mods.to_string() + &symbol(Keysym::from_char(c)).unwrap_or_default()
        }
        _ => name.into(),
    }
}

/// The name of a key. `plain` is the key without any modifiers. `None` for
/// modifiers, and for keys that have no name here.
pub fn key_name(key: &Key, plain: &Key, keypad: bool, mut mods: [bool; 3]) -> Option<String> {
    // Shift counts only if it does not change the key itself.
    let shift = std::mem::take(&mut mods[2]) && key == plain;
    let mut name = match key {
        Key::Character(text) => {
            let c = text.chars().next()?;
            mods[2] = shift && c.to_lowercase().eq(c.to_uppercase());
            // Those of the keypad have the same order as characters.
            let key = Keysym::new(0xFF80 + u32::from(c));
            return Some(with_mods(
                mods,
                &if keypad { symbol(key)? } else { c.into() },
            ));
        }
        Key::Named(NamedKey::Enter) if keypad => "Enter".into(),
        Key::Named(NamedKey::Enter) => "Return".into(),
        Key::Named(NamedKey::Backspace) => "BackSpace".into(),
        Key::Named(NamedKey::Space) => "space".into(),
        Key::Named(NamedKey::PageUp) => "Prior".into(),
        Key::Named(NamedKey::PageDown) => "Next".into(),
        Key::Named(NamedKey::PrintScreen) => "Print".into(),
        Key::Named(NamedKey::ContextMenu) => "Menu".into(),
        Key::Named(named) => format!("{named:?}").replacen("Arrow", "", 1),
        _ => return None,
    };
    if keypad {
        // With Num Lock, Shift is what makes it Home and not 7.
        mods[2] = shift && name == "Enter";
        name.insert_str(0, "KP_");
    } else if name == "Tab" && shift {
        name = "ISO_Left_Tab".into();
    } else {
        mods[2] = shift;
    }
    is_symbol(&name).then(|| with_mods(mods, &name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [bool; 3] = [false; 3];
    const CTRL: [bool; 3] = [true, false, false];
    const SHIFT: [bool; 3] = [false, false, true];

    #[test]
    fn characters_have_x_names() {
        for (key, plain, mods, expected) in [
            ("k", "k", NONE, "k"),
            ("K", "k", SHIFT, "K"),
            // With Caps Lock too.
            ("k", "k", SHIFT, "k"),
            (",", ",", CTRL, "C-comma"),
            (".", ".", [false, true, false], "M-period"),
            ("!", "1", SHIFT, "exclam"),
            ("X", "x", [true; 3], "C-M-X"),
            // Turkish Q: Shift-7, AltGr-Q and the letters.
            ("/", "7", [true, false, true], "C-slash"),
            ("@", "q", NONE, "at"),
            ("ş", "ş", NONE, "scedilla"),
            ("Ş", "ş", SHIFT, "Scedilla"),
            ("ı", "ı", NONE, "idotless"),
            ("İ", "i", SHIFT, "Iabovedot"),
            ("ğ", "ğ", NONE, "gbreve"),
            ("€", "e", NONE, "EuroSign"),
            ("₺", "t", NONE, "U20BA"),
            ("é", "é", NONE, "eacute"),
        ] {
            let [key, plain] = [key, plain].map(|c| Key::Character(c.into()));
            let name = key_name(&key, &plain, false, mods);
            assert_eq!(x_name(&name.unwrap()), expected);
        }
    }

    #[test]
    fn other_keys_have_x_names() {
        use NamedKey::*;
        for (key, keypad, mods, expected) in [
            (Delete, false, SHIFT, "S-Delete"),
            (Space, false, SHIFT, "S-space"),
            (Tab, false, SHIFT, "ISO_Left_Tab"),
            (Tab, false, CTRL, "C-Tab"),
            (Enter, false, NONE, "Return"),
            (Enter, true, SHIFT, "S-KP_Enter"),
            (Home, true, SHIFT, "KP_Home"),
            (PageUp, true, NONE, "KP_Prior"),
            (PageDown, false, [true; 3], "C-M-S-Next"),
            (ArrowLeft, false, NONE, "Left"),
            (Escape, false, CTRL, "C-Escape"),
            (F12, false, NONE, "F12"),
            (Backspace, false, NONE, "BackSpace"),
        ] {
            let key = Key::Named(key);
            let name = key_name(&key, &key, keypad, mods);
            assert_eq!(x_name(&name.unwrap()), expected);
        }
        for key in [Shift, Control, Alt, AltGraph, Super, CapsLock, MediaPlay] {
            let key = Key::Named(key);
            assert_eq!(key_name(&key, &key, false, [true; 3]), None);
        }
        for (text, expected) in [("+", "KP_Add"), ("7", "KP_7")] {
            let key = Key::Character(text.into());
            assert_eq!(key_name(&key, &key, true, NONE).unwrap(), expected);
        }
    }

    #[test]
    fn default_keys_exist_and_are_bound_once() {
        for section in [IMAGE, THUMBS] {
            let mut seen = Vec::new();
            for (action, only, keys, _) in ACTIONS.iter().filter(|a| fits(a.1, section)) {
                for key in keys.split(' ') {
                    let plain = key.trim_start_matches("C-");
                    assert!(plain.chars().count() == 1 || is_symbol(plain), "{key}");
                    assert!(!seen.contains(&key), "{action} {only}");
                    seen.push(key);
                }
            }
        }
        let bindings = Bindings::default();
        assert_eq!(bindings.find(IMAGE, "n"), Some("next"));
        assert_eq!(bindings.find(THUMBS, "n"), None);
        assert_eq!(bindings.find(MOUSE, "n"), None);
    }

    #[test]
    fn keys_can_be_bound_and_unbound() {
        let mut b = Bindings::default();
        for (section, key, action) in [
            (IMAGE, "C-,", "next"),
            (IMAGE, "[", "quit"),
            (IMAGE, "q", "none"),
            (THUMBS, "S-Delete", "remove"),
            (MOUSE, "C-wheel-up", "next"),
        ] {
            assert_eq!(b.bind(section, key, action), Some(()), "{key}");
        }
        for (key, action) in [("C-,", "next"), ("[", "quit"), ("q", "")] {
            assert_eq!(b.find(IMAGE, key), Some(action));
        }
        assert_eq!(b.find(THUMBS, "S-Delete"), Some("remove"));
        assert_eq!(b.find(THUMBS, "q"), Some("quit"));
        assert_eq!(b.find(MOUSE, "C-wheel-up"), Some("next"));
        let help = b.help(IMAGE);
        assert!(help.contains(&["n  space  C-,", "Next image"].map(String::from)));
        assert!(help.contains(&["[", "Quit"].map(String::from)));

        let before = b.clone();
        for (section, key, action) in [
            (IMAGE, "Retrun", "next"),
            (IMAGE, "comma", "next"),
            (IMAGE, "S-k", "next"),
            (IMAGE, "5", "next"),
            (IMAGE, "C-", "next"),
            (IMAGE, "x", "reload-all"),
            (THUMBS, "x", "next"),
            (IMAGE, "x", ""),
            (MOUSE, "x", "next"),
            ("nope", "x", "next"),
        ] {
            assert_eq!(b.bind(section, key, action), None, "{key} {action}");
        }
        assert_eq!(b, before);
    }
}
