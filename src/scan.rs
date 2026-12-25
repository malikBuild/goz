//! Finds the files to show: from the command line, folders and stdin.

use crate::args::Options;
use image::ImageFormat;
use std::{
    cmp::Ordering,
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

pub enum Found {
    /// The whole list, in place of what was known of it.
    All(Vec<PathBuf>),
    /// More files, for the end of the list.
    More(Vec<PathBuf>),
    Warning(String),
}

/// Passes on files as they turn up, so that a slow pipe can be watched.
pub fn scan(o: &Options, stdin: impl Read, found: &impl Fn(Found)) {
    if o.stdin {
        let read = read_paths(stdin, o.null, |paths| {
            found(Found::More(expand(paths, o, found)))
        });
        if let Err(e) = read {
            found(Found::Warning(format!("stdin: {e}")));
        }
        return found(Found::More(expand(o.files.clone(), o, found)));
    }
    if let [file] = o.files.as_slice()
        && o.siblings
        && !is_dir(file, o)
    {
        let mut files = Vec::new();
        // The file itself reports what is wrong.
        let _ = images_in(file.parent().unwrap_or(Path::new("")), o, &mut files);
        if !files.contains(file) {
            files.push(file.clone());
        }
        files.sort_by(|a, b| natural(a, b));
        return found(Found::All(files));
    }
    found(Found::All(expand(o.files.clone(), o, found)));
}

/// A folder of the user, as an environment variable tells, or else in the home
/// folder.
pub fn home(variable: &str, usual: &str) -> Option<PathBuf> {
    let var = |name| env::var_os(name).map(PathBuf::from);
    let given = var(variable).filter(|path| path.is_absolute());
    let inside = || Some(var("HOME")?.join(usual)).filter(|path| path.is_absolute());
    given.or_else(inside)
}

pub fn is_dir(path: &Path, o: &Options) -> bool {
    !o.assume_files && path.is_dir()
}

/// Reads paths that end in a line break or NUL, a batch at a time.
fn read_paths(
    mut from: impl Read,
    null: bool,
    mut each: impl FnMut(Vec<PathBuf>),
) -> io::Result<()> {
    let end = if null { 0 } else { b'\n' };
    let mut unfinished = Vec::new();
    let mut buffer = vec![0; 64 << 10];
    loop {
        let n = match from.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        unfinished.extend(&buffer[..n]);
        // The last path may lack its end.
        let complete = match unfinished.iter().rposition(|&b| b == end) {
            _ if n == 0 => unfinished.len(),
            Some(last) => last + 1,
            None => continue,
        };
        let batch: Vec<u8> = unfinished.drain(..complete).collect();
        let paths = batch.split(|&b| b == end).filter(|p| !p.is_empty());
        let paths: Vec<_> = paths.map(|p| OsString::from_vec(p.into()).into()).collect();
        if !paths.is_empty() {
            each(paths);
        }
        if n == 0 {
            return Ok(());
        }
    }
}

/// Replaces folders by the images in them.
fn expand(paths: Vec<PathBuf>, o: &Options, found: &impl Fn(Found)) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for path in paths {
        if !is_dir(&path, o) {
            files.push(path);
            continue;
        }
        let mut inside = Vec::new();
        if let Err(e) = images_in(&path, o, &mut inside) {
            found(Found::Warning(format!("{}: {e}", path.display())));
        }
        inside.sort_by(|a, b| natural(a, b));
        files.append(&mut inside);
    }
    files
}

fn images_in(dir: &Path, o: &Options, files: &mut Vec<PathBuf>) -> io::Result<()> {
    let here = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    for entry in fs::read_dir(here)?.flatten() {
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") && !o.hidden {
            continue;
        }
        let path = dir.join(name);
        // Links to folders are not followed, because they can form loops.
        if o.recursive && entry.file_type().is_ok_and(|t| t.is_dir()) {
            // A folder that cannot be read should not hide the others.
            let _ = images_in(&path, o, files);
        } else if is_image(&path) && path.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn is_image(path: &Path) -> bool {
    let jxl = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jxl"));
    jxl || ImageFormat::from_path(path).is_ok_and(|f| f.reading_enabled())
}

/// Orders names the way people do: ignoring case, and with 2 before 10.
/// Accented letters follow z, because real collation needs a locale library.
fn natural(a: &Path, b: &Path) -> Ordering {
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let (ka, kb) = (key(a), key(b));
    let (mut x, mut y) = (ka.as_str(), kb.as_str());
    while let (Some(cx), Some(cy)) = (x.chars().next(), y.chars().next()) {
        let order = if cx.is_ascii_digit() && cy.is_ascii_digit() {
            let (nx, ny) = (take_number(&mut x), take_number(&mut y));
            nx.len().cmp(&ny.len()).then(nx.cmp(ny))
        } else {
            x = &x[cx.len_utf8()..];
            y = &y[cy.len_utf8()..];
            cx.cmp(&cy)
        };
        if order.is_ne() {
            return order;
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// Splits leading digits off `s` and returns them without leading zeros.
fn take_number<'a>(s: &mut &'a str) -> &'a str {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (number, rest) = s.split_at(end);
    *s = rest;
    number.trim_start_matches('0')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, os::unix::ffi::OsStrExt};

    #[test]
    fn natural_order() {
        let sorted = [
            "1.png", "a2.png", "A10.png", "a10b.png", "b007", "b7", "b8", "göz", "çay",
        ];
        let mut files = sorted.map(PathBuf::from).to_vec();
        files.reverse();
        files.sort_by(|a, b| natural(a, b));
        assert_eq!(files, sorted.map(PathBuf::from));
    }

    /// Runs a scan, and returns the files in order.
    fn found(o: &Options, stdin: &[u8]) -> Vec<PathBuf> {
        let files = RefCell::new(Vec::new());
        scan(o, stdin, &|found| match found {
            Found::All(all) => *files.borrow_mut() = all,
            Found::More(mut more) => files.borrow_mut().append(&mut more),
            Found::Warning(w) => panic!("{w}"),
        });
        files.into_inner()
    }

    fn options(flags: &[&str], files: &[PathBuf]) -> Options {
        let flags = flags.iter().map(OsString::from);
        let args = flags.chain(files.iter().map(OsString::from));
        crate::args::parse(args, Options::usual()).unwrap()
    }

    #[test]
    fn scans_folders_and_siblings() {
        let dir = std::env::temp_dir().join(format!("goz-scan-{}", std::process::id()));
        fs::create_dir_all(dir.join("folder.png")).unwrap();
        for name in [
            "10.png",
            "9.JPG",
            ".hidden.png",
            "notes.txt",
            "folder.png/1.jxl",
        ] {
            fs::write(dir.join(name), "").unwrap();
        }
        let paths = |names: &[&str]| names.iter().map(|n| dir.join(n)).collect::<Vec<_>>();
        let folder = [dir.clone()];
        for (flags, files, expected) in [
            (&[][..], &folder[..], &["9.JPG", "10.png"][..]),
            (&["-r"], &folder, &["9.JPG", "10.png", "folder.png/1.jxl"]),
            (&["-H"], &folder, &[".hidden.png", "9.JPG", "10.png"]),
            (
                &[],
                &paths(&["notes.txt"]),
                &["9.JPG", "10.png", "notes.txt"],
            ),
            (&["--siblings=no"], &paths(&["10.png"]), &["10.png"]),
            (&[], &paths(&["10.png", "9.JPG"]), &["10.png", "9.JPG"]),
        ] {
            assert_eq!(
                found(&options(flags, files), b""),
                paths(expected),
                "{flags:?}"
            );
        }
        assert_eq!(
            found(&options(&["-o", "--assume-files"], &folder), b""),
            folder
        );
        for i in 20..50 {
            fs::write(dir.join(format!("{i}.png")), "").unwrap();
        }
        let files = found(&options(&[], &paths(&["30.png"])), b"");
        assert_eq!(files.len(), 32);
        assert!(files.is_sorted_by(|a, b| natural(a, b).is_lt()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stdin_paths_are_raw_bytes() {
        let names = |flags: &[&str], input: &[u8]| {
            let files = found(&options(flags, &["last".into()]), input).into_iter();
            files
                .map(|f| f.as_os_str().as_bytes().to_vec())
                .collect::<Vec<_>>()
        };
        let lines = b"a b.png\n\n \xFF\r\nno end\0";
        assert_eq!(
            names(&["-i"], lines),
            [&b"a b.png"[..], b" \xFF\r", b"no end\0", b"last"]
        );
        let nul = b"a\nb\0\0c";
        assert_eq!(names(&["-i0"], nul), [&b"a\nb"[..], b"c", b"last"]);
        assert_eq!(names(&["-i"], b""), [b"last"]);
    }

    #[test]
    fn paths_split_between_reads_are_joined() {
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
                self.0.read(&mut to[..1])
            }
        }
        let mut batches = Vec::new();
        read_paths(Slow(b"one\ntwo\nthree"), false, |p| batches.push(p)).unwrap();
        assert_eq!(
            batches,
            ["one", "two", "three"].map(|p| vec![PathBuf::from(p)])
        );
    }
}
