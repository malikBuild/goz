//! The files to browse, their marks, and the position among them.

use std::{
    collections::HashSet,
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
}

fn unmarked(files: Vec<PathBuf>) -> impl Iterator<Item = File> {
    files.into_iter().map(|path| File {
        path,
        marked: false,
    })
}

impl List {
    pub fn new(files: Vec<PathBuf>) -> Self {
        List {
            files: unmarked(files).collect(),
            ..Default::default()
        }
    }

    /// Swaps in a longer list, staying on the current file.
    pub fn replace(&mut self, files: Vec<PathBuf>) {
        let same = |f: &PathBuf| Some(f.as_path()) == self.current();
        let at = files.iter().position(same).unwrap_or(0);
        let marked = self.is_marked();
        *self = List::new(files);
        self.start_at(at);
        self.last_mark = at;
        if marked {
            self.toggle_mark();
        }
    }

    pub fn append(&mut self, files: Vec<PathBuf>) {
        self.files.extend(unmarked(files));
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

    #[test]
    fn replacing_keeps_the_place() {
        let mut l = List::new(vec!["3".into()]);
        l.toggle_mark();
        l.replace((1..=5).map(|i| i.to_string().into()).collect());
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
