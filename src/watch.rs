//! Notices when the current file changes on disk.

use crate::platform::file_id;
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

/// How often to look.
pub const PAUSE: Duration = Duration::from_millis(500);

/// Time, size and number of a file; `None` if it cannot be found.
pub type Stamp = Option<(SystemTime, u64, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let about = fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len(), file_id(&about)))
}

#[derive(Default)]
pub struct Watch {
    /// What the file was like when it was read.
    pub read: Stamp,
    /// The same at the last look.
    pub last: Stamp,
}

impl Watch {
    /// Whether the file has changed since it was read, but not since the last
    /// look: writing it may take a while.
    pub fn changed(&mut self, now: Stamp) -> bool {
        let changed = now != self.read && now == self.last;
        self.last = now;
        if changed {
            self.read = now;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_change_once_and_only_when_it_is_over() {
        let at = |size| Some((SystemTime::UNIX_EPOCH, size, 1));
        let mut watch = Watch {
            read: at(1),
            last: None,
        };
        let mut look = |now| watch.changed(now);
        assert_eq!([at(1), at(1)].map(&mut look), [false; 2]);
        // Being written, then finished.
        assert_eq!([at(2), at(3), at(4)].map(&mut look), [false; 3]);
        assert_eq!([at(4), at(4)].map(&mut look), [true, false]);
        // Replaced: gone only for a moment.
        assert_eq!([None, at(5), at(5)].map(&mut look), [false, false, true]);
        // Deleted, and back.
        assert_eq!([None, None, None].map(&mut look), [false, true, false]);
        assert_eq!([at(5), at(5)].map(&mut look), [false, true]);
        // Back to what was read before anything was reported.
        assert_eq!([at(6), at(5), at(5)].map(look), [false; 3]);
    }
}
