//! The files to browse, their marks, and the position among them.

use std::{
    collections::{HashMap, HashSet},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

struct File {
    path: PathBuf,
    marked: bool,
}

#[derive(Default)]
pub struct List {
    files: Vec<File>,
    at: usize,
    /// The file opened last. Differs from `at` while another is selected.
    viewed: usize,
    /// The file viewed before that one.
    previous: usize,
    backward: bool,
    /// The file marked or unmarked last.
    last_mark: usize,
    /// How many files at the end are left from the list before this one.
    kept: usize,
    /// Files the user took off the list.
    removed: HashSet<PathBuf>,
}

impl List {
    pub fn new(files: Vec<PathBuf>) -> Self {
        let mut list = List::default();
        list.append(files);
        list
    }

    /// Begins a new list. Of the old one, the current file and those marked
    /// stay: at the end, unless `append` finds their place.
    pub fn restart(&mut self) {
        let at = self.at;
        // A range begins at the current file if its beginning leaves.
        let last = Some(self.last_mark).filter(|&i| self.get(i).is_some_and(|f| f.1));
        let last = last.unwrap_or(at);
        let files = std::mem::take(&mut self.files).into_iter().enumerate();
        for (i, file) in files.filter(|(i, f)| *i == at || f.marked) {
            if i == at {
                self.start_at(self.files.len());
            }
            if i == last {
                self.last_mark = self.files.len();
            }
            self.files.push(file);
        }
        self.kept = self.files.len();
    }

    /// Adds files, except those that were removed.
    pub fn append(&mut self, files: Vec<PathBuf>) {
        let start = self.files.len() - self.kept;
        let kept = self.files.split_off(start);
        // The same file can be there more than once.
        let mut old = HashMap::<_, Vec<_>>::new();
        for (i, file) in kept.iter().enumerate() {
            old.entry(file.path.as_path()).or_default().push(i);
        }
        let mut places = vec![None; kept.len()];
        for path in files {
            if self.removed.contains(&path) {
                continue;
            }
            let mut marked = false;
            for i in old.remove(path.as_path()).unwrap_or_default() {
                places[i] = Some(self.files.len());
                marked |= kept[i].marked;
            }
            self.files.push(File { path, marked });
        }
        let found = self.files.len();
        for (file, place) in kept.into_iter().zip(&mut places) {
            if place.is_none() {
                *place = Some(self.files.len());
                self.files.push(file);
            }
        }
        self.kept = self.files.len() - found;
        let others = [&mut self.viewed, &mut self.previous, &mut self.last_mark];
        for index in others.into_iter().chain([&mut self.at]) {
            let place = index.checked_sub(start).and_then(|i| *places.get(i)?);
            *index = place.unwrap_or(*index);
        }
    }

    /// The marked files that are only listed for their mark.
    pub fn strays(&self) -> usize {
        let kept = self.files.iter().rev().take(self.kept);
        kept.filter(|f| f.marked).count()
    }

    /// Whether the files are in more than one folder.
    pub fn spread(&self) -> bool {
        let mut folders = self.files.iter().map(|f| f.path.parent());
        let first = folders.next();
        folders.any(|folder| Some(folder) != first)
    }

    /// Makes this the first file to be viewed.
    pub fn start_at(&mut self, at: usize) {
        (self.at, self.viewed, self.previous) = (at, at, at);
    }

    /// The current file is being opened.
    pub fn view(&mut self) {
        if self.viewed != self.at {
            self.previous = std::mem::replace(&mut self.viewed, self.at);
        }
    }

    pub fn get(&self, index: usize) -> Option<(&Path, bool)> {
        let file = self.files.get(index)?;
        Some((&file.path, file.marked))
    }

    pub fn current(&self) -> Option<&Path> {
        self.files.get(self.at).map(|f| f.path.as_path())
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
            self.at = to;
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
        self.removed.extend(self.current().map(Path::to_path_buf));
        self.remove_at(self.at);
    }

    /// Takes files off the list that are gone.
    pub fn forget(&mut self, gone: &HashSet<PathBuf>) {
        for index in (0..self.files.len()).rev() {
            if gone.contains(&self.files[index].path) {
                self.remove_at(index);
            }
        }
    }

    fn remove_at(&mut self, at: usize) {
        if at < self.files.len() {
            self.kept -= usize::from(at + self.kept >= self.files.len());
            self.files.remove(at);
        }
        let others = [&mut self.viewed, &mut self.previous, &mut self.last_mark];
        for index in others.into_iter().chain([&mut self.at]) {
            if *index > at {
                *index -= 1;
            }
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
        near.filter_map(|i| Some(self.files.get(i)?.path.clone()))
            .collect()
    }

    pub fn is_marked(&self) -> bool {
        self.files.get(self.at).is_some_and(|f| f.marked)
    }

    pub fn mark(&mut self, index: usize, marked: bool) {
        if let Some(file) = self.files.get_mut(index) {
            file.marked = marked;
            self.last_mark = index;
        }
    }

    pub fn toggle_mark(&mut self) {
        self.mark(self.at, !self.is_marked());
    }

    /// Gives every file from the last one marked or unmarked up to the current
    /// one the same state.
    pub fn mark_range(&mut self) {
        let Some(last) = self.files.get(self.last_mark) else {
            return;
        };
        let marked = last.marked;
        let range = self.last_mark.min(self.at)..=self.last_mark.max(self.at);
        for file in &mut self.files[range] {
            file.marked = marked;
        }
        self.last_mark = self.at;
    }

    pub fn invert_marks(&mut self) {
        self.files.iter_mut().for_each(|f| f.marked = !f.marked);
    }

    pub fn clear_marks(&mut self) {
        self.files.iter_mut().for_each(|f| f.marked = false);
    }

    /// Goes past `by` marked files, or to the last one there is.
    pub fn step_marked(&mut self, by: isize) {
        let marked = |i: &usize| self.files[*i].marked;
        let skip = by.unsigned_abs();
        let to = if by > 0 {
            let after = (self.at + 1..self.files.len()).filter(marked);
            after.take(skip).last()
        } else {
            (0..self.at).rev().filter(marked).take(skip).last()
        };
        if let Some(to) = to {
            self.go(to);
        }
    }

    /// The marked files, or the current one if there are none and `pick` is set.
    pub fn marked(&self, pick: bool) -> Vec<&Path> {
        let marked = self.files.iter().filter(|f| f.marked);
        let marked: Vec<_> = marked.map(|f| f.path.as_path()).collect();
        match self.current().filter(|_| pick && marked.is_empty()) {
            Some(current) => vec![current],
            None => marked,
        }
    }
}

/// Paths as they were given, each followed by `end`.
pub fn lines(paths: &[&Path], end: u8) -> Vec<u8> {
    let bytes = |path: &&Path| [path.as_os_str().as_bytes(), &[end]].concat();
    paths.iter().flat_map(bytes).collect()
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
        l.view();
        l.view();
        l.go(5);
        l.go(2);
        l.view();
        l.go_previous();
        l.view();
        assert_eq!(at(&l), "8", "the sixth was only selected");
        l.go_previous();
        l.view();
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

    /// Has a scan find files, in two parts.
    fn rescan(l: &mut List, first: &[&str], more: &[&str]) {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect();
        l.restart();
        l.append(paths(first));
        l.append(paths(more));
    }

    fn names(l: &List) -> String {
        let names = l.files.iter().map(|f| f.path.to_str().unwrap());
        names.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn scans_keep_the_file_marks_and_removals() {
        let mut l = List::new(
            ["a/1", "a/2", "a/3", "b/1", "b/2"]
                .map(PathBuf::from)
                .into(),
        );
        l.go(1);
        l.remove();
        for i in [0, 2, 3] {
            l.mark(i, true);
        }
        l.go(2);
        rescan(&mut l, &["b/1", "b/2"], &[]);
        assert_eq!(names(&l), "b/1 b/2 a/1");
        assert_eq!(
            (at(&l), &*marks(&l), l.strays()),
            ("b/1", "b/1 b/2 a/1 ", 1)
        );
        l.go(1);
        l.view();
        // The current file and one mark turn up late.
        rescan(&mut l, &["a/1", "a/2", "a/3"], &["b/0", "b/1", "b/2"]);
        assert_eq!(names(&l), "a/1 a/3 b/0 b/1 b/2");
        assert_eq!(
            (at(&l), &*marks(&l), l.strays()),
            ("b/2", "a/1 b/1 b/2 ", 0)
        );
        l.go_previous();
        assert_eq!(at(&l), "b/2", "no other was viewed since");
    }

    #[test]
    fn what_is_not_found_can_change_during_a_scan() {
        let mut l = list(5);
        l.go(3);
        l.invert_marks();
        l.restart();
        l.append(vec!["2".into(), "6".into()]);
        assert_eq!(
            (names(&l), at(&l), l.strays()),
            ("2 6 1 3 4 5".into(), "4", 4)
        );
        l.remove();
        l.go(1);
        l.remove();
        l.append(["4", "1", "7"].map(PathBuf::from).into());
        assert_eq!(
            (names(&l), at(&l), l.strays()),
            ("2 1 7 3 5".into(), "1", 2)
        );
        l.forget(&["3".into(), "5".into()].into());
        assert_eq!(l.strays(), 0);
        rescan(&mut l, &[], &[]);
        assert_eq!((names(&l), at(&l)), ("2 1".into(), "1"));
        let mut l = List::default();
        rescan(&mut l, &[], &["a"]);
        assert_eq!(names(&l), "a");
    }

    #[test]
    fn scans_keep_the_range_and_join_copies() {
        let mut l = List::new(["a/1", "a/2", "a/3", "a/2"].map(PathBuf::from).into());
        l.go(1);
        l.toggle_mark();
        l.go(3);
        rescan(&mut l, &["a/1", "a/2"], &["a/3", "a/4"]);
        assert_eq!((names(&l), at(&l)), ("a/1 a/2 a/3 a/4".into(), "a/2"));
        assert!(!l.spread());
        l.go(2);
        rescan(&mut l, &["0"], &["a/1", "a/2", "a/3", "a/4"]);
        assert!(l.spread());
        l.go(4);
        l.mark_range();
        assert_eq!(marks(&l), "a/2 a/3 a/4 ");
    }

    #[test]
    fn scanning_keeps_the_place() {
        let mut l = List::new(vec!["3".into()]);
        l.toggle_mark();
        rescan(&mut l, &["1", "2", "3"], &["4", "5"]);
        assert_eq!((at(&l), l.number(), l.len()), ("3", 3, 5));
        assert_eq!(l.marked(false), [Path::new("3")]);
        l.go_previous();
        assert_eq!(at(&l), "3", "nothing else was viewed");
    }

    fn marks(l: &List) -> String {
        String::from_utf8(lines(&l.marked(false), b' ')).unwrap()
    }

    #[test]
    fn marks_ranges_and_inverts() {
        let mut l = list(6);
        l.go(1);
        l.toggle_mark();
        l.go(3);
        l.mark_range();
        assert_eq!(marks(&l), "2 3 4 ");
        l.go(2);
        l.toggle_mark();
        l.go(1);
        l.mark_range();
        assert_eq!(marks(&l), "4 ", "a range can also unmark, and go backward");
        l.invert_marks();
        assert_eq!(marks(&l), "1 2 3 5 6 ");
        l.clear_marks();
        assert_eq!(marks(&l), "");
    }

    #[test]
    fn steps_between_marks() {
        let mut l = list(9);
        for i in [1, 4, 7] {
            l.go(i);
            l.toggle_mark();
        }
        l.go(0);
        for (by, expected) in [(1, "2"), (1, "5"), (9, "8"), (1, "8"), (-2, "2"), (-1, "2")] {
            l.step_marked(by);
            assert_eq!(at(&l), expected);
        }
    }

    #[test]
    fn marks_survive_removal() {
        let mut l = list(5);
        l.go(3);
        l.toggle_mark();
        l.go(1);
        l.remove();
        assert_eq!(marks(&l), "4 ");
        l.go(3);
        l.mark_range();
        assert_eq!(marks(&l), "4 5 ");
        l.remove();
        assert_eq!(marks(&l), "4 ");
        (0..5).for_each(|_| l.remove());
        l.toggle_mark();
        l.mark_range();
        l.step_marked(1);
        assert_eq!(marks(&l), "");
    }

    #[test]
    fn deleted_files_leave_the_list() {
        let mut l = list(6);
        for i in [2, 4] {
            l.go(i);
            l.view();
            l.toggle_mark();
        }
        l.forget(&["2", "4", "6", "9"].map(PathBuf::from).into());
        assert_eq!((at(&l), l.number(), &*marks(&l)), ("5", 3, "3 5 "));
        l.go_previous();
        assert_eq!(at(&l), "3");
        l.forget(&["3".into()].into());
        assert_eq!(at(&l), "5", "the next one follows");
        l.forget(&["1".into(), "5".into()].into());
        assert_eq!((l.current(), l.len()), (None, 0));
    }

    #[test]
    fn prints_paths_as_given() {
        use std::{ffi::OsStr, path::PathBuf};
        let odd = |b: &'static [u8]| PathBuf::from(OsStr::from_bytes(b));
        let mut l = List::new(vec![odd(b"./a\nb"), odd(b"x//\xFF "), "c".into()]);
        assert_eq!(lines(&l.marked(false), 0), b"");
        assert_eq!(lines(&l.marked(true), 0), b"./a\nb\0");
        l.invert_marks();
        assert_eq!(lines(&l.marked(true), 0), b"./a\nb\0x//\xFF \0c\0");
    }
}
