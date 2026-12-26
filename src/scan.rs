//! Finds the files to show: from the command line, folders and stdin.

use crate::{args::Options, platform};
use image::ImageFormat;
use std::{
    cmp::Ordering,
    env,
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

/// How often to pass on files, at most.
const PAUSE: Duration = Duration::from_millis(100);

pub enum Found {
    /// The first files of the list, in place of what was known of it.
    All(Vec<PathBuf>),
    /// More files, for the end of the list.
    More(Vec<PathBuf>),
    Warning(String),
}

/// Passes on files in order as they turn up, until told to `stop`, so that a
/// slow pipe or a large tree can be watched.
pub fn scan(o: &Options, stdin: impl Read, stop: &AtomicBool, found: &impl Fn(Found)) {
    let mut walk = Walk {
        o,
        stop,
        found,
        files: Vec::new(),
        sent: None,
    };
    if o.stdin {
        let read = read_paths(stdin, o.null, |paths| {
            walk.expand(paths);
            walk.send(true);
        });
        if let Err(e) = read {
            found(Found::Warning(format!("stdin: {e}")));
        }
    }
    match o.files.as_slice() {
        [file] if o.siblings && !o.stdin && !is_dir(file, o) => {
            // The file itself reports what is wrong.
            let _ = walk.folder(file.parent().unwrap_or(Path::new("")), Some(file));
        }
        files => walk.expand(files.to_vec()),
    }
    walk.send(true);
}

struct Walk<'a, F> {
    o: &'a Options,
    stop: &'a AtomicBool,
    found: &'a F,
    /// Not passed on yet.
    files: Vec<PathBuf>,
    /// When some were passed on last.
    sent: Option<Instant>,
}

impl<F: Fn(Found)> Walk<'_, F> {
    /// Passes on what there is, if it is time or has to be `now`.
    fn send(&mut self, now: bool) {
        let files = match self.sent {
            Some(sent) if self.files.is_empty() || !now && sent.elapsed() < PAUSE => return,
            None if self.files.is_empty() && !now => return,
            _ => std::mem::take(&mut self.files),
        };
        let first = self.sent.replace(Instant::now()).is_none();
        (self.found)(if first {
            Found::All(files)
        } else {
            Found::More(files)
        });
    }

    /// Adds files, and the images in folders.
    fn expand(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if !is_dir(&path, self.o) {
                self.files.push(path);
            } else if let Err(e) = self.folder(&path, None) {
                (self.found)(Found::Warning(format!("{}: {e}", path.display())));
            }
        }
    }

    /// Adds the images in a folder, and `file` in any case. Those in its
    /// subfolders follow, if they are wanted.
    fn folder(&mut self, dir: &Path, file: Option<&PathBuf>) -> io::Result<()> {
        let here = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut entries = fs::read_dir(here);
        for entry in entries.as_mut().into_iter().flatten().flatten() {
            if self.stop.load(Relaxed) {
                return Ok(());
            }
            if !self.o.hidden && platform::is_hidden(&entry) {
                continue;
            }
            let name = entry.file_name();
            let path = match file.filter(|file| cfg!(windows) && is_named(file, &name)) {
                Some(file) => file.clone(),
                None => dir.join(name),
            };
            // Links to folders are not followed, because they can form loops.
            if self.o.recursive && entry.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(path);
            } else if is_image(&path) && path.is_file() {
                files.push(path);
            }
        }
        // Closes the folder, as there can be many inside each other.
        let result = entries.map(drop);
        files.extend(file.filter(|file| !files.contains(file)).cloned());
        files.sort_by(|a, b| natural(a, b));
        folders.sort_by(|a, b| natural(a, b));
        self.files.append(&mut files);
        self.send(false);
        for folder in folders {
            // A folder that cannot be read should not hide the others.
            let _ = self.folder(&folder, None);
        }
        result
    }
}

/// Whether a file has this name for Windows, which ignores case.
fn is_named(file: &Path, name: &OsStr) -> bool {
    let lower = |name: &OsStr| name.to_string_lossy().to_lowercase();
    file.file_name().map(lower) == Some(lower(name))
}

/// A folder of the user, as an environment variable tells, or else in the home
/// folder.
pub fn home([variable, usual]: [&str; 2]) -> Option<PathBuf> {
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
        let paths = batch.split(|&b| b == end);
        let paths = paths.map(|path| platform::path(path.into()));
        let paths: Vec<_> = paths.filter(|p| !p.as_os_str().is_empty()).collect();
        if !paths.is_empty() {
            each(paths);
        }
        if n == 0 {
            return Ok(());
        }
    }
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
    let key = |p: &Path| {
        let text = p.to_string_lossy().to_lowercase();
        // Both can stand in a path.
        if cfg!(windows) {
            text.replace('\\', "/")
        } else {
            text
        }
    };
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
    use std::{cell::RefCell, ffi::OsString, slice::from_ref};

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
        scan(o, stdin, &AtomicBool::new(false), &|found| match found {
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
    fn walks_trees_in_order_and_stops() {
        let dir = std::env::temp_dir().join(format!("goz-tree-{}", std::process::id()));
        let sorted = [
            "b.png",
            "z.png",
            "2/x.png",
            "2/a/1.png",
            "10/1.png",
            "çay/ığdır/1.png",
            "çay/ığdır/şu/a.png",
        ];
        let sorted = sorted.map(|name| dir.join(name));
        for file in &sorted {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        fs::create_dir_all(dir.join("5/empty")).unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::write(dir.join(".hidden/1.png"), "").unwrap();
        #[cfg(unix)]
        for (to, link) in [(&dir, "2/loop"), (&dir.join("2"), "3")] {
            std::os::unix::fs::symlink(to, dir.join(link)).unwrap();
        }
        let o = options(&["-r"], &[dir.join("z.png")]);
        assert_eq!(found(&o, b""), sorted);
        assert_eq!(found(&options(&["-rH"], from_ref(&dir)), b"").len(), 8);
        assert!(
            options(&["-r", "--recursive=no"], from_ref(&dir))
                == options(&[], std::slice::from_ref(&dir))
        );

        // The first files come at once, and those after a stop do not.
        let (stop, files) = (AtomicBool::new(false), RefCell::new(Vec::new()));
        scan(&o, io::empty(), &stop, &|found| match found {
            Found::All(first) => {
                stop.store(true, Relaxed);
                *files.borrow_mut() = first;
            }
            _ => panic!("it went on"),
        });
        assert_eq!(*files.borrow(), sorted[..2]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stdin_paths_are_raw_bytes() {
        let names = |flags: &[&str], input: &[u8]| {
            let files = found(&options(flags, &["last".into()]), input).into_iter();
            files
                .map(|f| f.as_os_str().as_encoded_bytes().to_vec())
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

    #[cfg(windows)]
    #[test]
    fn names_as_windows_has_them() {
        let o = options(&["-i", "--assume-files"], &["last".into()]);
        let files = found(&o, "C:\\ğ ı.png\r\n\r\n\\\\server\\ş\\a.png".as_bytes());
        let expected = ["C:\\ğ ı.png", "\\\\server\\ş\\a.png", "last"];
        assert_eq!(files, expected.map(PathBuf::from));

        // Case and slashes differ from what the folder says.
        let dir = env::temp_dir().join(format!("goz-names-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["Şub.PNG", "a.png", "z.png"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let given = PathBuf::from(format!("{}/şub.png", dir.display()).replace('\\', "/"));
        let expected = ["a.png", "z.png", "şub.png"].map(|name| dir.join(name));
        let files = found(&options(&[], from_ref(&given)), b"");
        assert_eq!(files, expected);
        // Paths that differ in slashes are equal, but -o prints them as given.
        assert_eq!(files[2].as_os_str(), given.as_os_str());
        let given = PathBuf::from(format!("{}/m.txt", dir.display()).replace('\\', "/"));
        let expected = ["a.png", "m.txt", "z.png", "Şub.PNG"].map(|name| dir.join(name));
        assert_eq!(found(&options(&[], &[given]), b""), expected);
        fs::remove_dir_all(dir).unwrap();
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
