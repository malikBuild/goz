//! Plays an animation: which frame to show, and when the next one is due.

use crate::{
    decode::{Frame, Picture, animation, guard},
    runner::Runner,
};
use image::metadata::LoopCount;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Animations up to this size stay in memory, so that looping costs nothing.
const KEEP: usize = 128 << 20;
/// Frames decoded ahead of the current one.
const AHEAD: usize = 2;

pub enum Message {
    Frame(Arc<Frame>),
    /// The file ended. Its frames follow again from the first one.
    End {
        broken: bool,
    },
}

/// Decodes the frames of a file over and over, a few ahead of the player.
pub struct Stream {
    messages: Receiver<Message>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Stream {
    /// Leaves out the first `skip` frames the first time. `wake` is called
    /// after each message.
    pub fn start(path: PathBuf, mut skip: usize, wake: impl Fn() + Send + 'static) -> Self {
        let (sender, messages) = sync_channel(AHEAD);
        let runner = Runner {
            urgent: Arc::new(AtomicBool::new(true)),
            cancel: Arc::default(),
        };
        let cancel = runner.cancel.clone();
        thread::spawn(move || {
            while play_once(&path, skip, &runner, &sender, &wake) {
                skip = 0;
            }
        });
        Stream { messages, cancel }
    }
}

/// Sends every frame of the file. Returns whether to go on.
fn play_once(
    path: &Path,
    skip: usize,
    runner: &Runner,
    sender: &SyncSender<Message>,
    wake: &impl Fn(),
) -> bool {
    let send = |message| {
        let sent = sender.send(message).is_ok();
        wake();
        sent
    };
    let opened = guard(|| animation(path, runner.clone()));
    let mut count = 0;
    let mut broken = true;
    if let Ok(Some(mut animation)) = opened {
        loop {
            match guard(|| animation.frames.next().transpose()) {
                Ok(Some(frame)) => {
                    count += 1;
                    if count > skip && !send(Message::Frame(Arc::new(frame))) {
                        return false;
                    }
                }
                end => {
                    broken = end.is_err();
                    break;
                }
            }
        }
    }
    send(Message::End { broken }) && count > 0
}

enum Fetch {
    Frame(Arc<Frame>),
    /// Not decoded yet.
    Wait,
    /// There is no such frame.
    End,
}

pub struct Player {
    /// Starts a stream that skips a number of frames.
    open: Box<dyn Fn(usize) -> Stream>,
    stream: Option<Stream>,
    /// Index of the next frame from the stream.
    next: usize,
    /// The frames so far, while they fit in `KEEP`; empty after that.
    kept: Vec<Arc<Frame>>,
    keep: bool,
    /// Known once the end has been reached.
    total: Option<usize>,
    /// All frames were just collected, for `take_picture`.
    collected: bool,
    pub broken: bool,

    index: usize,
    /// Used in place of the delays in the file.
    pace: Option<Duration>,
    delay: Duration,
    /// When the current frame has been shown long enough; `None` if stopped.
    due: Option<Instant>,
    /// The frame that follows the current one.
    upcoming: usize,
    /// The frame to stop at after a step.
    goal: Option<usize>,
    waiting: bool,
    plays: LoopCount,
    /// Plays still to go, counting this one; `None` if endless.
    left: Option<u32>,
    ended: bool,
}

fn count(plays: LoopCount) -> Option<u32> {
    match plays {
        LoopCount::Infinite => None,
        LoopCount::Finite(n) => Some(n.get()),
    }
}

impl Player {
    /// Starts at the first frame. `None` for a still image.
    pub fn new(
        picture: &Picture,
        open: impl Fn(usize) -> Stream + 'static,
        playing: bool,
        pace: Option<Duration>,
        now: Instant,
    ) -> Option<Self> {
        let plays = picture.plays?;
        let delay = pace.unwrap_or(picture.frames[0].delay);
        let kept = picture.frames.clone();
        Some(Player {
            stream: (!picture.complete).then(|| open(kept.len())),
            open: Box::new(open),
            next: kept.len(),
            keep: true,
            total: picture.complete.then_some(kept.len()),
            kept,
            collected: false,
            broken: picture.incomplete,
            index: 0,
            pace,
            delay,
            due: playing.then(|| now + delay),
            upcoming: 1,
            goal: None,
            waiting: false,
            plays,
            left: count(plays),
            ended: false,
        })
    }

    /// Returns the frame to show from now on, if it changed.
    pub fn tick(&mut self, now: Instant) -> Option<Arc<Frame>> {
        self.waiting = false;
        while let Some(goal) = self.goal {
            match self.fetch(goal) {
                Fetch::Frame(frame) => {
                    self.goal = None;
                    self.set(goal, &frame);
                    return Some(frame);
                }
                Fetch::Wait => return None,
                Fetch::End => {
                    let last = self.total.unwrap_or(1).saturating_sub(1);
                    self.goal = (last != self.index).then_some(last);
                }
            }
        }
        let due = self.due.filter(|&due| due <= now)?;
        let mut fetched = self.fetch(self.upcoming);
        if matches!(fetched, Fetch::End) {
            if self.left == Some(1) || self.total <= Some(1) {
                self.due = None;
                self.ended = true;
                return None;
            }
            self.left = self.left.map(|n| n - 1);
            self.upcoming = 0;
            fetched = self.fetch(0);
        }
        let Fetch::Frame(frame) = fetched else {
            return None;
        };
        self.set(self.upcoming, &frame);
        // Keep time over small delays, but do not rush after a long one.
        let start = if now - due < self.delay { due } else { now };
        self.due = Some(start + self.delay);
        Some(frame)
    }

    fn set(&mut self, index: usize, frame: &Frame) {
        self.index = index;
        self.upcoming = index + 1;
        self.delay = self.pace.unwrap_or(frame.delay);
    }

    /// When to call `tick` again. `None` means not before the stream wakes us.
    pub fn deadline(&self) -> Option<Instant> {
        self.due.filter(|_| !self.waiting)
    }

    pub fn toggle(&mut self, now: Instant) {
        if self.due.take().is_some() {
            return;
        }
        self.goal = None;
        if std::mem::take(&mut self.ended) {
            self.left = count(self.plays);
            self.upcoming = 0;
            self.due = Some(now);
        } else {
            self.due = Some(now + self.delay);
        }
    }

    /// Pauses, and moves by a number of frames; stops at the first and last.
    pub fn step(&mut self, by: isize) {
        self.due = None;
        self.ended = false;
        let from = self.goal.unwrap_or(self.index);
        let goal = from.saturating_add_signed(by);
        self.goal = (goal != self.index).then_some(goal);
    }

    /// The frame number, and the count if it is known.
    pub fn position(&self) -> (usize, Option<usize>) {
        (self.index + 1, self.total)
    }

    pub fn playing(&self) -> bool {
        self.due.is_some()
    }

    /// The whole animation, once, when all of it turned out to fit in memory.
    pub fn take_picture(&mut self) -> Option<Picture> {
        std::mem::take(&mut self.collected).then(|| Picture {
            frames: self.kept.clone(),
            complete: true,
            plays: Some(self.plays),
            incomplete: self.broken,
            size: self.kept[0].image.dimensions(),
        })
    }

    fn fetch(&mut self, index: usize) -> Fetch {
        if let Some(frame) = self.kept.get(index) {
            return Fetch::Frame(frame.clone());
        }
        if self.total.is_some_and(|total| index >= total) {
            return Fetch::End;
        }
        if self.stream.is_none() || self.next > index {
            self.next = index;
            self.stream = Some((self.open)(index));
        }
        while let Some(stream) = &self.stream {
            match stream.messages.try_recv() {
                Ok(Message::Frame(frame)) => {
                    let at = self.next;
                    self.next += 1;
                    if self.keep {
                        self.kept.push(frame.clone());
                        self.keep = self.kept.iter().map(|f| f.image.len()).sum::<usize>() <= KEEP;
                        if !self.keep {
                            self.kept = Vec::new();
                        }
                    }
                    if at == index {
                        return Fetch::Frame(frame);
                    }
                }
                Ok(Message::End { broken }) => {
                    self.broken |= broken;
                    self.total = Some(self.next);
                    self.next = 0;
                    if self.keep {
                        self.stream = None;
                        self.collected = true;
                    }
                    return Fetch::End;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The file can no longer be read. Stay on this frame.
                    self.due = None;
                    self.goal = None;
                    break;
                }
            }
        }
        self.waiting = true;
        Fetch::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use std::{cell::RefCell, num::NonZeroU32, rc::Rc};

    fn frame(id: u32, delay: u64, bytes: u32) -> Arc<Frame> {
        let image = RgbaImage::new(bytes / 4, 1);
        let delay = Duration::from_millis(delay + u64::from(id));
        Arc::new(Frame { image, delay })
    }

    /// A player over frames that last 100, 101, 102... ms, and the log of
    /// how many frames each stream was asked to skip.
    fn player(
        n: u32,
        bytes: u32,
        plays: u32,
        broken: bool,
    ) -> (Player, Rc<RefCell<Vec<usize>>>, Instant) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let opened = log.clone();
        let open = move |skip| {
            opened.borrow_mut().push(skip);
            let (sender, messages) = sync_channel(1000);
            for start in [skip as u32, 0, 0, 0] {
                for id in start..n {
                    sender.send(Message::Frame(frame(id, 100, bytes))).unwrap();
                }
                sender.send(Message::End { broken }).unwrap();
            }
            Stream {
                messages,
                cancel: Arc::default(),
            }
        };
        let picture = Picture {
            frames: vec![frame(0, 100, bytes)],
            complete: false,
            plays: Some(NonZeroU32::new(plays).map_or(LoopCount::Infinite, LoopCount::Finite)),
            incomplete: false,
            size: (1, 1),
        };
        let now = Instant::now();
        (
            Player::new(&picture, open, true, None, now).unwrap(),
            log,
            now,
        )
    }

    /// Follows deadlines, and lists (time in ms, frame index).
    fn run(p: &mut Player, start: Instant, changes: usize) -> Vec<(u64, usize)> {
        let mut seen = Vec::new();
        while let (Some(due), true) = (p.deadline(), seen.len() < changes) {
            assert!(
                p.tick(due - Duration::from_millis(1)).is_none(),
                "too early"
            );
            if p.tick(due).is_some() {
                seen.push(((due - start).as_millis() as u64, p.index));
            }
        }
        seen
    }

    #[test]
    fn keeps_time_and_loops_from_memory() {
        let (mut p, log, t) = player(3, 4, 0, false);
        let expected = [(100, 1), (201, 2), (303, 0), (403, 1), (504, 2), (606, 0)];
        assert_eq!(run(&mut p, t, 6), expected);
        assert_eq!(
            *log.borrow(),
            [1],
            "one stream, which skips the known frame"
        );
        assert!(p.stream.is_none());
        assert_eq!(p.take_picture().unwrap().frames.len(), 3);
        assert!(p.take_picture().is_none());
    }

    #[test]
    fn finite_loops_end_on_the_last_frame_and_can_restart() {
        let (mut p, _, t) = player(2, 4, 2, false);
        assert_eq!(
            run(&mut p, t, 99).iter().map(|s| s.1).collect::<Vec<_>>(),
            [1, 0, 1]
        );
        assert_eq!((p.deadline(), p.playing()), (None, false));
        p.toggle(t);
        assert_eq!(
            run(&mut p, t, 99).iter().map(|s| s.1).collect::<Vec<_>>(),
            [0, 1, 0, 1]
        );
    }

    #[test]
    fn late_frames_are_not_skipped_or_rushed() {
        let (mut p, _, t) = player(9, 4, 0, false);
        let late = t + Duration::from_millis(5000);
        assert!(p.tick(late).is_some());
        assert_eq!(p.index, 1);
        assert_eq!(p.deadline(), Some(late + Duration::from_millis(101)));
    }

    #[test]
    fn a_fixed_pace_replaces_the_delays() {
        let (mut p, _, t) = player(3, 4, 0, false);
        p.pace = Some(Duration::from_millis(20));
        assert_eq!(run(&mut p, t, 3), [(100, 1), (120, 2), (140, 0)]);
    }

    #[test]
    fn steps_pause_and_stop_at_both_ends() {
        let (mut p, _, t) = player(5, 4, 0, false);
        for (by, index) in [(2, 2), (-1, 1), (99, 4), (1, 4), (-99, 0), (-1, 0)] {
            p.step(by);
            p.tick(t);
            assert_eq!(p.index, index, "after {by}");
            assert_eq!(p.deadline(), None);
        }
        assert_eq!(p.position(), (1, Some(5)));
        p.toggle(t);
        assert_eq!(run(&mut p, t, 1), [(100, 1)]);
    }

    #[test]
    fn large_animations_are_streamed() {
        let (mut p, log, t) = player(4, 50 << 20, 0, false);
        assert_eq!(
            run(&mut p, t, 5).iter().map(|s| s.1).collect::<Vec<_>>(),
            [1, 2, 3, 0, 1]
        );
        assert!(p.kept.is_empty() && p.take_picture().is_none());
        assert_eq!(*log.borrow(), [1], "looping needs no new stream");
        p.step(-1);
        p.tick(t);
        assert_eq!(p.index, 0);
        p.step(99);
        p.tick(t);
        assert_eq!(p.index, 3);
        assert_eq!(*log.borrow(), [1, 0], "only going back does");
    }

    #[test]
    fn damage_and_single_frames() {
        let (mut p, _, t) = player(2, 4, 0, true);
        assert_eq!(run(&mut p, t, 3).len(), 3, "the good frames loop");
        assert!(p.broken);
        let (mut p, _, t) = player(1, 4, 0, false);
        assert_eq!(run(&mut p, t, 3), []);
        assert_eq!(p.deadline(), None, "nothing to wait for");
    }

    #[test]
    fn waits_for_slow_or_dead_streams() {
        let (sender, messages) = sync_channel(9);
        let (mut p, _, t) = player(2, 4, 0, false);
        p.stream = Some(Stream {
            messages,
            cancel: Arc::default(),
        });
        let t = t + Duration::from_millis(100);
        assert!(p.tick(t).is_none());
        assert_eq!(p.deadline(), None, "no busy waiting");
        sender.send(Message::Frame(frame(1, 100, 4))).unwrap();
        assert!(p.tick(t).is_some());
        drop(sender);
        assert!(p.tick(t + Duration::from_secs(1)).is_none());
        assert_eq!(p.deadline(), None);
    }
}
