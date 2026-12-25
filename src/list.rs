//! The files to browse, and the position among them.

use image::ImageFormat;
use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct List {
    files: Vec<PathBuf>,
    at: usize,
    /// The file viewed before this one.
    previous: usize,
    backward: bool,
}

impl List {
    pub fn new(files: Vec<PathBuf>) -> Self {
        List {
            files,
            ..Default::default()
        }
    }

    /// Swaps in a longer list, staying on the current file.
    pub fn replace(&mut self, files: Vec<PathBuf>) {
        let same = |f: &PathBuf| Some(f.as_path()) == self.current();
        self.at = files.iter().position(same).unwrap_or(0);
        self.previous = self.at;
        self.files = files;
    }

    pub fn current(&self) -> Option<&Path> {
        self.files.get(self.at).map(PathBuf::as_path)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// The position to show, counting from 1.
    pub fn number(&self) -> usize {
        self.at + 1
    }

    /// Goes to an index, or the nearest one that exists.
    pub fn go(&mut self, to: usize) {
        let to = to.min(self.files.len().saturating_sub(1));
        if to != self.at {
            self.backward = to < self.at;
            self.previous = std::mem::replace(&mut self.at, to);
        }
    }

    pub fn step(&mut self, by: isize) {
        self.go(self.at.saturating_add_signed(by));
    }

    pub fn go_previous(&mut self) {
        self.go(self.previous);
    }

    /// Takes the current file off the list; the next one becomes current.
    pub fn remove(&mut self) {
        if self.at < self.files.len() {
            self.files.remove(self.at);
        }
        if self.previous > self.at {
            self.previous -= 1;
        }
        self.at = self.at.min(self.files.len().saturating_sub(1));
    }

    /// The files worth loading in advance, likeliest first.
    pub fn neighbours(&self) -> Vec<PathBuf> {
        let mut near = [Some(self.at + 1), self.at.checked_sub(1)];
        if self.backward {
            near.reverse();
        }
        let near = near.into_iter().flatten();
        near.filter_map(|i| self.files.get(i).cloned()).collect()
    }
}

/// Turns command-line paths into the list of files. Reads directories.
pub fn scan(args: Vec<PathBuf>, siblings: bool) -> Vec<PathBuf> {
    if let [file] = args.as_slice()
        && siblings
        && !file.is_dir()
    {
        let mut files = images_in(file.parent().unwrap_or(Path::new(""))).unwrap_or_default();
        if !files.contains(file) {
            files.push(file.clone());
            files.sort_by(|a, b| natural(a, b));
        }
        return files;
    }
    let expand = |arg: PathBuf| match arg.is_dir() {
        true => images_in(&arg).unwrap_or_else(|e| {
            eprintln!("goz: {}: {e}", arg.display());
            Vec::new()
        }),
        false => vec![arg],
    };
    args.into_iter().flat_map(expand).collect()
}

fn images_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let here = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let mut files: Vec<_> = fs::read_dir(here)?
        .flatten()
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .map(|e| dir.join(e.file_name()))
        .filter(|p| is_image(p) && p.is_file())
        .collect();
    files.sort_by(|a, b| natural(a, b));
    Ok(files)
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

    fn list(n: usize) -> List {
        List::new((1..=n).map(|i| i.to_string().into()).collect())
    }

    fn at(list: &List) -> &str {
        list.current().unwrap().to_str().unwrap()
    }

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

    #[test]
    fn steps_stop_at_the_ends() {
        let mut l = list(30);
        l.step(3);
        assert_eq!(at(&l), "4");
        l.step(20);
        l.step(20);
        assert_eq!(at(&l), "30");
        l.step(isize::MIN);
        assert_eq!(at(&l), "1");
        l.go(usize::MAX);
        assert_eq!(at(&l), "30");
    }

    #[test]
    fn previous_swaps_and_survives_removal() {
        let mut l = list(9);
        l.go(7);
        l.go(2);
        l.go_previous();
        assert_eq!(at(&l), "8");
        l.go_previous();
        l.remove();
        assert_eq!(at(&l), "4");
        l.go_previous();
        assert_eq!(at(&l), "8");
    }

    #[test]
    fn removing_everything() {
        let mut l = list(2);
        l.go(1);
        l.remove();
        assert_eq!(at(&l), "1");
        l.remove();
        assert_eq!(l.current(), None);
        l.remove();
        l.step(1);
        assert!(l.neighbours().is_empty());
    }

    #[test]
    fn neighbours_follow_the_direction() {
        let mut l = list(5);
        assert_eq!(l.neighbours(), [PathBuf::from("2")]);
        l.go(3);
        assert_eq!(l.neighbours(), ["5", "3"].map(PathBuf::from));
        l.step(-1);
        assert_eq!(l.neighbours(), ["2", "4"].map(PathBuf::from));
    }

    #[test]
    fn replacing_keeps_the_place() {
        let mut l = List::new(vec!["3".into()]);
        l.replace(list(5).files);
        assert_eq!((at(&l), l.number(), l.len()), ("3", 3, 5));
    }

    #[test]
    fn scans_folders_and_siblings() {
        let dir = std::env::temp_dir().join(format!("goz-scan-{}", std::process::id()));
        fs::create_dir_all(dir.join("folder.png")).unwrap();
        for name in ["10.png", "9.JPG", ".hidden.png", "notes.txt"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let paths = |names: &[&str]| names.iter().map(|n| dir.join(n)).collect::<Vec<_>>();
        assert_eq!(scan(vec![dir.clone()], true), paths(&["9.JPG", "10.png"]));
        let all = paths(&["9.JPG", "10.png", "notes.txt"]);
        assert_eq!(scan(paths(&["notes.txt"]), true), all);
        assert_eq!(scan(paths(&["10.png"]), false), paths(&["10.png"]));
        let two = paths(&["10.png", "9.JPG"]);
        assert_eq!(scan(two.clone(), true), two);
        fs::remove_dir_all(dir).unwrap();
    }
}
