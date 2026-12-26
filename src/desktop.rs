//! Makes goz the default app for images, and undoes it, by a desktop entry and
//! the user's `mimeapps.list`.

use crate::{args::Stop, scan::home};
use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, Write},
    os::unix::fs::{MetadataExt, fchown},
    path::Path,
    process,
};

/// Goes above the types if the list has no such group yet. The comment tells
/// the header from one of the user.
const HEADER: &str = "# Added by goz --set-default\n[Default Applications]\n";
/// Tells our desktop entry from one that someone else wrote.
const MARK: &str = "# Written by goz --set-default, which also replaces it.\n";

/// What `decode` can open, by the present and former names of shared-mime-info
/// and others in use. The aliases that it knows need no entry.
const TYPES: &str = "image/jxl;image/png;image/apng;image/vnd.mozilla.apng;image/jpeg;\
image/webp;image/gif;image/bmp;image/tiff;image/vnd.microsoft.icon;image/x-icon;image/qoi;\
image/x-tga;image/x-portable-anymap;image/x-portable-bitmap;image/x-portable-graymap;\
image/x-portable-pixmap;image/x-portable-arbitrarymap;image/vnd.radiance;image/x-hdr;\
image/x-farbfeld";

/// Sets or unsets the default. Returns an exit code and what to print.
pub fn run(set: bool) -> Stop {
    match change(set) {
        Ok(text) => (0, text),
        Err(e) => (1, format!("goz: {e}\n")),
    }
}

fn change(set: bool) -> Result<String, String> {
    let folder = |variable, usual| home([variable, usual]).ok_or("HOME is not set");
    let entry = folder("XDG_DATA_HOME", ".local/share")?.join("applications/goz.desktop");
    let config = folder("XDG_CONFIG_HOME", ".config")?;
    let list = config.join("mimeapps.list");
    let (old_entry, old_list) = (read(&entry)?, read(&list)?);
    let ours = old_entry.is_empty() || old_entry.starts_with(MARK);
    let new_entry = match (set, ours) {
        (true, true) => {
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            desktop_entry(&exe).ok_or_else(|| {
                format!("{}: a desktop entry cannot start this path", exe.display())
            })?
        }
        (true, false) => return Err(format!("{}: not from goz, move it away", entry.display())),
        (false, true) => String::new(),
        (false, false) => old_entry.clone(),
    };
    let new_list = edit(&old_list, set);
    let mut steps = [
        (&entry, &old_entry, &new_entry),
        (&list, &old_list, &new_list),
    ];
    if !set {
        // The list never names an entry that is not there.
        steps.reverse();
    }
    let [(path, old, new), second] = steps;
    replace(path, old, new)?;
    replace(second.0, second.1, second.2).inspect_err(|_| drop(replace(path, new, old)))?;

    let now = if set { "now" } else { "not" };
    let mut text = format!("goz is {now} the default app for images\n");
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    for desktop in desktops.to_lowercase().split(':').filter(|_| set) {
        let file = config.join(format!("{desktop}-mimeapps.list"));
        if read(&file).is_ok_and(|list| list.contains("image/")) {
            text += &format!("but {} counts for more\n", file.display());
        }
    }
    Ok(text)
}

/// The text of a file, empty if there is none.
fn read(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        text => text.map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// Changes a file in one step, or removes it if nothing is left in it.
fn replace(path: &Path, old: &str, new: &str) -> Result<(), String> {
    let write = || {
        let link = path.is_symlink();
        if new.is_empty() && !link {
            return fs::remove_file(path);
        }
        let real = if link {
            path.canonicalize()?
        } else {
            path.into()
        };
        fs::create_dir_all(real.parent().unwrap_or(&real))?;
        let temporary = real.with_file_name(format!(".goz-{}.tmp", process::id()));
        let mut file = File::create_new(&temporary)?;
        let mut fill = || {
            if let Ok(about) = real.metadata() {
                fchown(&file, Some(about.uid()), Some(about.gid()))?;
                file.set_permissions(about.permissions())?;
            }
            file.write_all(new.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, &real)
        };
        fill().inspect_err(|_| drop(fs::remove_file(&temporary)))
    };
    let done = if new == old { Ok(()) } else { write() };
    done.map_err(|e| format!("{}: {e}", path.display()))
}

/// Puts goz before the other apps, which stay as they were for when it is
/// taken out again.
fn edit(text: &str, set: bool) -> String {
    let (mut out, mut group, mut start) = (String::new(), "", None);
    let mut missing: Vec<_> = TYPES.split(';').collect();
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end();
        if bare.trim_start().starts_with('[') {
            group = bare.trim_start();
        }
        let (key, apps) = bare.split_once('=').unwrap_or_default();
        let known = TYPES.split(';').any(|t| t == key.trim());
        let add = set && known && group == "[Default Applications]";
        let take = known && (!set || group == "[Removed Associations]");
        let others = apps.split(';').filter(|app| app.trim() != "goz.desktop");
        let mut new = others.collect::<Vec<_>>().join(";");
        if add {
            missing.retain(|t| *t != key.trim());
            new.insert_str(0, "goz.desktop;");
        }
        if !(add || take) || new == apps {
            out += line;
        } else if !new.is_empty() {
            out += &[&line[..=key.len()], &new, &line[bare.len()..]].concat();
        }
        if group == "[Default Applications]" && start.is_none() && line.ends_with('\n') {
            start = Some(out.len());
        }
    }
    if set && !missing.is_empty() {
        // Else at the top, since the last line may have no end.
        let at = start.unwrap_or_else(|| {
            out.insert_str(0, HEADER);
            HEADER.len()
        });
        out.insert_str(at, &(missing.join("=goz.desktop;\n") + "=goz.desktop;\n"));
    } else if !set && let Some(rest) = out.strip_prefix(HEADER) {
        let mut below = rest
            .lines()
            .take_while(|l| !l.trim_start().starts_with('['));
        if below.all(|l| l.starts_with('#') || !l.contains('=')) {
            return rest.into();
        }
    }
    out
}

fn desktop_entry(exe: &Path) -> Option<String> {
    let exec = quote(exe.to_str()?)?;
    // It is not for menus: without a file, goz has nothing to show.
    Some(format!(
        "{MARK}[Desktop Entry]
Type=Application
Name=göz
GenericName=Image Viewer
Exec={exec} %F
Icon=image-x-generic
NoDisplay=true
StartupWMClass=goz
Categories=Graphics;2DGraphics;RasterGraphics;Viewer;
MimeType={TYPES};
"
    ))
}

/// Writes a program for `Exec`, which has its own escapes inside those of all
/// values. `None` for a path that cannot work: the specification forbids `=`,
/// and GLib looks for the program without undoing the escape of `%`.
fn quote(path: &str) -> Option<String> {
    if path.contains(|c: char| "=%".contains(c) || c.is_control()) {
        return None;
    }
    let mut out = path.replace('\\', r"\\\\");
    for c in ['"', '`', '$'] {
        out = out.replace(c, &format!(r"\\{c}"));
    }
    // Some versions of xdg-open do not understand quotes.
    let plain = |c: char| c.is_alphanumeric() || "/._-+".contains(c);
    let quote = if path.chars().all(plain) { "" } else { "\"" };
    Some(format!("{quote}{out}{quote}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the lines about one type after setting, that setting again
    /// changes nothing, and that unsetting gives `after`.
    fn check(before: &str, about: &str, expected: &[&str], after: &str) {
        let set = edit(before, true);
        let found: Vec<_> = set.lines().filter(|l| l.contains(about)).collect();
        assert_eq!(found, expected, "{before}");
        assert_eq!(edit(&set, true), set, "{before}");
        for kind in TYPES.split(';') {
            let first = format!("{kind}=goz.desktop;");
            assert!(set.replace(' ', "").contains(&first), "{kind}: {before}");
        }
        assert_eq!(edit(&set, false), after, "{before}");
        assert_eq!(edit(after, false), after, "{before}");
    }

    #[test]
    fn undo_restores_the_list() {
        let png = "image/png=";
        let ours: &[_] = &["image/png=goz.desktop;"];
        let both: &[_] = &["image/png=goz.desktop;feh.desktop;"];
        for (before, expected) in [
            ("", ours),
            ("[Default Applications]\n", ours),
            ("[Default Applications]", ours),
            ("# a=b\n\n[Default Applications]\n# c\n[X]\ny=z\n", ours),
            (" [Default Applications] \nimage/png=feh.desktop;\n", both),
            (
                "# Mine\n\n[Added Associations]\nimage/gif=feh.desktop;",
                ours,
            ),
            (
                "[Default Applications]\ntext/html=a.desktop\n\n[Other]\nx=y",
                ours,
            ),
            ("[Default Applications]\nimage/png=feh.desktop;\n", both),
            ("[Default Applications]\nimage/png=feh.desktop;", both),
            (
                "[X]\na\n[Default Applications]\n# c\nimage/png=feh.desktop;\n\n",
                both,
            ),
            ("[Default Applications]\r\nimage/png = feh.desktop\r\n", &[]),
        ] {
            check(before, png, expected, before);
        }
    }

    #[test]
    fn takes_over_entries_of_goz() {
        let before = "[Default Applications]\nimage/png=feh.desktop;goz.desktop;\n\
            image/gif=goz.desktop;\nimage/svg+xml=goz.desktop\nimage/avif=a.desktop\n\
            [Removed Associations]\nimage/png=goz.desktop;b.desktop;\n\
            [Unknown]\nimage/png=goz2.desktop\n#image/png=goz.desktop\n";
        let set = [
            "image/png=goz.desktop;feh.desktop;",
            "image/png=b.desktop;",
            "image/png=goz2.desktop",
            "#image/png=goz.desktop",
        ];
        let after = "[Default Applications]\nimage/png=feh.desktop;\n\
            image/svg+xml=goz.desktop\nimage/avif=a.desktop\n\
            [Removed Associations]\nimage/png=b.desktop;\n\
            [Unknown]\nimage/png=goz2.desktop\n#image/png=goz.desktop\n";
        check(before, "image/png=", &set, after);
        let svg = "image/svg+xml=goz.desktop";
        check(before, "image/svg", &[svg], after);
        // Another default chosen since then stays.
        let list = edit("", true).replace("/png=goz", "/png=feh");
        let left = [HEADER, "image/png=feh.desktop;\n"].concat();
        assert_eq!(edit(&list, false), left);
    }

    #[test]
    fn keeps_the_header_in_use() {
        let list = edit("[X]\ny=z\n", true).replace("]\nimage/jxl", "]\na/b=c.desktop\nimage/jxl");
        // The header stays for what the user has put below it.
        let left = [HEADER, "a/b=c.desktop\n[X]\ny=z\n"].concat();
        assert_eq!(edit(&list, false), left);
    }

    #[test]
    fn quotes_programs() {
        for (path, exec) in [
            ("/usr/bin/goz", "/usr/bin/goz"),
            ("/ö/goz", "/ö/goz"),
            ("/a b/goz", r#""/a b/goz""#),
            (r#"/a"b"#, r#""/a\\"b""#),
            ("/$a`b", r#""/\\$a\\`b""#),
            (r"/a\b", r#""/a\\\\b""#),
        ] {
            assert_eq!(quote(path).as_deref(), Some(exec), "{path}");
        }
        assert_eq!(quote("/a=b").or(quote("/a\nb")).or(quote("/a%b")), None);
    }

    #[test]
    fn writes_through_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = env::temp_dir().join(format!("goz-{}-list", process::id()));
        let (real, link) = (dir.join("real/list"), dir.join("list"));
        replace(&real, "", "a").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        symlink("real/list", &link).unwrap();
        replace(&link, "a", "b").unwrap();
        assert!(link.is_symlink() && fs::read(&real).unwrap() == b"b");
        assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        replace(&real, "b", "").unwrap();
        // It cannot be told where to write.
        assert!(replace(&link, "", "c").is_err() && link.is_symlink());
        assert_eq!(fs::read_dir(dir.join("real")).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
