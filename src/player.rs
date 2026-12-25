//! Plays an animation: which frame to show, and when the next one is due.

use crate::{
    decode::{Picture, animation, guard},
    render::pieces,
    runner::Runner,
};
use image::{RgbaImage, metadata::LoopCount};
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

/// Animations stay in memory up to this size, counting only what changes from
/// frame to frame, so that they need not be decoded again to loop.
const KEEP: usize = 128 << 20;
/// Frames decoded ahead of the current one.
const AHEAD: usize = 2;
/// Changes are found in squares with this side.
const BLOCK: u32 = 32;

/// What turns one frame into the next.
pub struct Patch {
    /// Rectangles: x, y, width, height.
    pub places: Vec<[u32; 4]>,
    /// The pixels of one rectangle after another.
    pub pixels: Vec<u8>,
    pub delay: Duration,
}

impl Patch {
    /// Holds all of the new image if there is no old one.
    fn new(old: Option<&RgbaImage>, new: &RgbaImage, delay: Duration) -> Self {
        let (width, height) = new.dimensions();
        // Where part of a row lies in both.
        let part = |x: u32, y: u32, w: u32| {
            let at = (y as usize * width as usize + x as usize) * 4;
            at..at + w as usize * 4
        };
        let mut places: Vec<[u32; 4]> = Vec::new();
        match old.filter(|old| old.dimensions() == new.dimensions()) {
            None => places.push([0, 0, width, height]),
            Some(old) => {
                for (y, h) in pieces(height, BLOCK) {
                    for (x, w) in pieces(width, BLOCK) {
                        let same = |y| old.as_raw()[part(x, y, w)] == new.as_raw()[part(x, y, w)];
                        if (y..y + h).all(same) {
                            continue;
                        }
                        match places.last_mut() {
                            Some(last) if last[1] == y && last[0] + last[2] == x => last[2] += w,
                            _ => places.push([x, y, w, h]),
                        }
                    }
                }
            }
        }
        let size = places.iter().map(|p| p[2] as usize * p[3] as usize * 4);
        let mut pixels = Vec::with_capacity(size.sum());
        for &[x, y, w, h] in &places {
            (y..y + h).for_each(|y| pixels.extend_from_slice(&new.as_raw()[part(x, y, w)]));
        }
        Patch {
            places,
            pixels,
            delay,
        }
    }
}

pub enum Message {
    /// The first one is the whole frame.
    Frame(Arc<Patch>),
    /// The file ended. Its frames follow again from the first one.
    End { broken: bool },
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
            ..Default::default()
        };
        let cancel = runner.cancel.clone();
        thread::spawn(move || {
            let mut last = None;
            while play_once(&path, skip, &mut last, &runner, &sender, &wake) {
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
    last: &mut Option<RgbaImage>,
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
                    if count <= skip {
                        continue;
                    }
                    let patch = Patch::new(last.as_ref(), &frame.image, frame.delay);
                    *last = Some(frame.image);
                    if !send(Message::Frame(Arc::new(patch))) {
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
    /// It is on its way to the screen. Contains its delay.
    Frame(Duration),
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
    kept: Vec<Arc<Patch>>,
    keep: bool,
    /// Known once the end has been reached.
    total: Option<usize>,
    pub broken: bool,
    /// To be drawn, in this order, over what was drawn before.
    pub changes: Vec<Arc<Patch>>,
    /// The frame, and its delay, that this results in. It runs ahead of
    /// `index` on the way to a distant frame.
    at: (usize, Duration),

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
        let first = picture.frame.delay;
        let delay = pace.unwrap_or(first);
        Some(Player {
            stream: Some(open(0)),
            open: Box::new(open),
            next: 0,
            kept: Vec::new(),
            keep: true,
            total: None,
            broken: picture.incomplete,
            changes: Vec::new(),
            at: (0, first),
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

    /// Moves on to the next frame, if it is time. Returns whether it did. Either
    /// way there may be `changes` to draw.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.waiting = false;
        while let Some(goal) = self.goal {
            match self.fetch(goal) {
                Fetch::Frame(delay) => {
                    self.goal = None;
                    self.set(goal, delay);
                    return true;
                }
                Fetch::Wait => return false,
                Fetch::End => {
                    let last = self.total.unwrap_or(1).saturating_sub(1);
                    self.goal = self.away(last);
                }
            }
        }
        let Some(due) = self.due.filter(|&due| due <= now) else {
            return false;
        };
        let mut fetched = self.fetch(self.upcoming);
        if matches!(fetched, Fetch::End) {
            if self.left == Some(1) || self.total <= Some(1) {
                self.due = None;
                self.ended = true;
                return false;
            }
            self.left = self.left.map(|n| n - 1);
            self.upcoming = 0;
            fetched = self.fetch(0);
        }
        let Fetch::Frame(delay) = fetched else {
            return false;
        };
        self.set(self.upcoming, delay);
        // Keep time over small delays, but do not rush after a long one.
        let start = if now - due < self.delay { due } else { now };
        self.due = Some(start + self.delay);
        true
    }

    /// The frame as a goal, unless it is reached already.
    fn away(&self, frame: usize) -> Option<usize> {
        ((frame, frame) != (self.index, self.at.0)).then_some(frame)
    }

    fn set(&mut self, index: usize, delay: Duration) {
        self.index = index;
        self.upcoming = index + 1;
        self.delay = self.pace.unwrap_or(delay);
    }

    /// When to call `tick` again. `None` means not before the stream wakes us.
    pub fn deadline(&self) -> Option<Instant> {
        self.due.filter(|_| !self.waiting)
    }

    pub fn toggle(&mut self, now: Instant) {
        if self.due.take().is_some() {
            return;
        }
        if self.goal.take().is_some() {
            let (index, delay) = self.at;
            self.set(index, delay);
        }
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
        self.goal = self.away(from.saturating_add_signed(by));
    }

    /// The frame number, and the count if it is known.
    pub fn position(&self) -> (usize, Option<usize>) {
        (self.index + 1, self.total)
    }

    /// Frames per second that the file asks for now.
    pub fn rate(&self) -> f64 {
        1.0 / self.at.1.as_secs_f64()
    }

    pub fn playing(&self) -> bool {
        self.due.is_some()
    }

    fn draw(&mut self, index: usize, patch: Arc<Patch>) {
        self.at = (index, patch.delay);
        self.changes.push(patch);
    }

    fn fetch(&mut self, index: usize) -> Fetch {
        // Going back starts again from the first frame.
        let from = if self.at.0 <= index { self.at.0 + 1 } else { 0 };
        for i in from..self.kept.len().min(index + 1) {
            self.draw(i, self.kept[i].clone());
        }
        if self.at.0 == index {
            return Fetch::Frame(self.at.1);
        }
        if self.total.is_some_and(|total| index >= total) {
            return Fetch::End;
        }
        // After the last frame the stream is about to start over by itself.
        if self.stream.is_none() || self.next > index && self.total != Some(self.next) {
            self.next = index;
            self.stream = Some((self.open)(index));
        }
        while let Some(stream) = &self.stream {
            match stream.messages.try_recv() {
                Ok(Message::Frame(patch)) => {
                    if self.keep {
                        self.kept.push(patch.clone());
                        self.keep = self.kept.iter().map(|p| p.pixels.len()).sum::<usize>() <= KEEP;
                        if !self.keep {
                            self.kept = Vec::new();
                        }
                    }
                    self.draw(self.next, patch);
                    self.next += 1;
                    if self.at.0 == index {
                        return Fetch::Frame(self.at.1);
                    }
                }
                Ok(Message::End { broken }) => {
                    self.broken |= broken;
                    self.total = Some(self.next.max(1));
                    let end = self.next <= index;
                    self.next = 0;
                    if self.keep {
                        self.stream = None;
                    }
                    if end {
                        return Fetch::End;
                    }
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
    use crate::decode::Frame;
    use std::{cell::RefCell, num::NonZeroU32, rc::Rc};

    /// The place tells which frame it is.
    fn frame(id: u32, delay: u64, bytes: u32) -> Arc<Patch> {
        Arc::new(Patch {
            places: vec![[id, 0, bytes / 4, 1]],
            pixels: vec![0; bytes as usize],
            delay: Duration::from_millis(delay + u64::from(id)),
        })
    }

    /// The frames to draw since the last call, in order.
    fn drawn(p: &mut Player) -> Vec<u32> {
        let changes = std::mem::take(&mut p.changes);
        changes.iter().map(|patch| patch.places[0][0]).collect()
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
            frame: Frame::new(RgbaImage::new(1, 1), Duration::from_millis(100)),
            plays: Some(NonZeroU32::new(plays).map_or(LoopCount::Infinite, LoopCount::Finite)),
            incomplete: false,
            size: (1, 1),
            about: Default::default(),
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
            assert!(!p.tick(due - Duration::from_millis(1)), "too early");
            if p.tick(due) {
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
        assert_eq!(*log.borrow(), [0], "one stream");
        assert!(p.stream.is_none());
        assert_eq!(drawn(&mut p), [0, 1, 2, 0, 1, 2, 0]);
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
        assert!(p.tick(late));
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
        // All that lies between is drawn too; going back starts over.
        let expected = [0, 1, 2, 0, 1, 2, 3, 4, 0];
        assert_eq!(drawn(&mut p), expected);
        assert_eq!(p.position(), (1, Some(5)));
        p.toggle(t);
        assert_eq!(run(&mut p, t, 1), [(100, 1)]);
    }

    #[test]
    fn large_animations_are_streamed() {
        let (mut p, log, t) = player(4, 50 << 20, 0, false);
        assert_eq!(
            run(&mut p, t, 9).iter().map(|s| s.1).collect::<Vec<_>>(),
            [1, 2, 3, 0, 1, 2, 3, 0, 1]
        );
        assert!(p.kept.is_empty());
        assert_eq!(*log.borrow(), [0], "looping needs no new stream");
        p.step(-1);
        p.tick(t);
        assert_eq!(p.index, 0);
        p.step(99);
        p.tick(t);
        assert_eq!(p.index, 3);
        assert_eq!(*log.borrow(), [0, 0], "only going back does");
    }

    #[test]
    fn a_step_undone_on_the_way_draws_the_old_frame_again() {
        let (sender, messages) = sync_channel(9);
        let (mut p, _, t) = player(0, 4, 0, false);
        p.stream = Some(Stream {
            messages,
            cancel: Arc::default(),
        });
        (0..3).for_each(|id| sender.send(Message::Frame(frame(id, 100, 4))).unwrap());
        p.step(5);
        assert!(!p.tick(t));
        assert_eq!((drawn(&mut p), p.index), (vec![0, 1, 2], 0));
        p.step(-5);
        assert!(p.tick(t));
        assert_eq!((drawn(&mut p), p.index), (vec![0], 0));
    }

    #[test]
    fn patches_rebuild_every_frame() {
        let (w, h) = (100, 70);
        let mut old = RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let whole = Patch::new(None, &old, Duration::ZERO);
        assert_eq!((whole.places.len(), &whole.pixels), (1, old.as_raw()));
        let same = Patch::new(Some(&old), &old, Duration::ZERO);
        assert!(same.places.is_empty() && same.pixels.is_empty());
        // Two far corners, and both sides of a border between squares.
        let mut new = old.clone();
        for (x, y) in [(0, 0), (99, 69), (31, 40), (32, 40)] {
            new.put_pixel(x, y, image::Rgba([9, 9, 9, 9]));
        }
        let patch = Patch::new(Some(&old), &new, Duration::ZERO);
        let places = [[0, 0, 32, 32], [0, 32, 64, 32], [96, 64, 4, 6]];
        assert_eq!(patch.places, places);
        let mut pixels = patch.pixels.chunks(4);
        for [x, y, w, h] in patch.places {
            for (y, x) in (y..y + h).flat_map(|y| (x..x + w).map(move |x| (y, x))) {
                old.get_pixel_mut(x, y)
                    .0
                    .copy_from_slice(pixels.next().unwrap());
            }
        }
        assert!(old == new && pixels.next().is_none());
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
        assert!(!p.tick(t));
        assert_eq!(p.deadline(), None, "no busy waiting");
        (0..2).for_each(|id| sender.send(Message::Frame(frame(id, 100, 4))).unwrap());
        assert!(p.tick(t));
        drop(sender);
        assert!(!p.tick(t + Duration::from_secs(1)));
        assert_eq!(p.deadline(), None);
    }
}
