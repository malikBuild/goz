//! Decodes images in the background, and keeps those that are near.

use crate::{decode::Picture, runner::Runner};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

/// The largest image to load in advance, or to keep.
const LIMIT: usize = 128 << 20;

pub type Outcome = Result<Arc<Picture>, String>;

/// What to load: a file, and the longest side to shrink it to. Zero is the
/// whole image.
pub type Key = (PathBuf, u32);

/// A finished job, sent to the UI thread.
pub struct Loaded {
    pub id: u64,
    pub key: Key,
    pub outcome: Outcome,
}

#[derive(Clone)]
struct Job {
    id: u64,
    key: Key,
    /// It started as a preload, which gives up on large images.
    preload: bool,
    /// Set while it is the current file.
    urgent: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

/// Decides what to decode next and what to keep. Knows nothing of threads.
struct Queue {
    workers: usize,
    limit: usize,
    current: Option<Key>,
    /// Neither started nor kept yet, most urgent first.
    pending: VecDeque<Key>,
    /// Jobs whose result is still wanted.
    jobs: Vec<Job>,
    /// Workers in use, including those finishing a cancelled job.
    busy: usize,
    next_id: u64,
    cache: HashMap<Key, Outcome>,
}

impl Queue {
    fn new(workers: usize, limit: usize) -> Self {
        Queue {
            workers,
            limit,
            current: None,
            pending: VecDeque::new(),
            jobs: Vec::new(),
            busy: 0,
            next_id: 0,
            cache: HashMap::new(),
        }
    }

    /// Replaces everything asked for before, and drops what is left out. The
    /// current file is not loaded if it is `shown` already.
    fn want(&mut self, current: Option<Key>, shown: bool, preload: Vec<Key>) {
        // Once it is shown, it only waits to become a neighbour.
        let alone = shown && preload.is_empty();
        let mut wanted: VecDeque<_> = current.iter().cloned().chain(preload).collect();
        // Any thumbnail can fill in for the image. There can be thousands.
        let near: HashSet<&Path> = wanted.iter().map(|key| &*key.0).collect();
        self.cache.retain(|key, _| match key.1 {
            0 => wanted.contains(key) && !alone,
            _ => near.contains(&*key.0),
        });
        self.jobs
            .retain(|job| wanted.contains(&job.key) || cancel(job));
        self.current = current;
        for job in &self.jobs {
            let urgent = self.is_current(&job.key);
            job.urgent.store(urgent, Ordering::Relaxed);
        }
        wanted.retain(|key| {
            let loaded = self.cache.contains_key(key) || shown && self.is_current(key);
            !loaded && !self.jobs.iter().any(|j| j.key == *key)
        });
        self.pending = wanted;
    }

    fn start(&mut self) -> Option<Job> {
        let urgent = self.pending.front().is_some_and(|key| self.is_current(key));
        // One worker stays free for whatever the user opens next, and the
        // current file gets the CPU to itself.
        let alone = self.jobs.iter().any(|j| self.is_current(&j.key));
        if !urgent && (alone || self.busy + 1 >= self.workers) {
            return None;
        }
        let job = Job {
            id: self.next_id,
            key: self.pending.pop_front()?,
            preload: !urgent,
            urgent: Arc::new(AtomicBool::new(urgent)),
            cancel: Arc::default(),
        };
        self.next_id += 1;
        self.busy += 1;
        self.jobs.push(job.clone());
        Some(job)
    }

    fn is_current(&self, key: &Key) -> bool {
        self.current.as_ref() == Some(key)
    }

    /// Stores a result, unless the job was cancelled. Returns whether it counts.
    fn finish(&mut self, job: &Job, outcome: &Outcome) -> bool {
        self.busy -= 1;
        let Some(i) = self.jobs.iter().position(|j| j.id == job.id) else {
            return false;
        };
        self.jobs.remove(i);
        if outcome.is_err() && job.preload && job.key.1 == 0 {
            // It may just be too large. That matters once it is opened.
            if self.is_current(&job.key) {
                self.pending.push_front(job.key.clone());
            }
            return false;
        }
        // A bad file may be a good one by the time it is opened again.
        let keep = |p: &Arc<Picture>| p.bytes() <= self.limit;
        if outcome.as_ref().map_or(job.key.1 != 0, keep) {
            self.cache.insert(job.key.clone(), outcome.clone());
        }
        true
    }

    fn forget(&mut self, gone: &dyn Fn(&Key) -> bool) {
        self.cache.retain(|key, _| !gone(key));
        // The next `want` starts the others again. Of what arrives later, none
        // has an old id then.
        self.jobs.retain(cancel);
    }
}

/// Always false, to drop the job from its list.
fn cancel(job: &Job) -> bool {
    job.cancel.store(true, Ordering::Relaxed);
    false
}

pub struct Loader(Arc<(Mutex<Queue>, Condvar)>);

impl Loader {
    /// Workers `load` files, and stop when `notify` returns false.
    pub fn new(
        load: impl Fn(&Key, Runner) -> Result<Picture, String> + Clone + Send + 'static,
        notify: impl Fn(Loaded) -> bool + Clone + Send + 'static,
    ) -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let workers = cores.saturating_sub(1).max(2);
        let shared = Arc::new((Mutex::new(Queue::new(workers, LIMIT)), Condvar::new()));
        for _ in 0..workers {
            let (shared, load, notify) = (shared.clone(), load.clone(), notify.clone());
            thread::spawn(move || {
                let (queue, wake) = &*shared;
                let mut q = queue.lock().unwrap();
                loop {
                    let Some(job) = q.start() else {
                        q = wake.wait(q).unwrap();
                        continue;
                    };
                    drop(q);
                    let runner = Runner {
                        urgent: job.urgent.clone(),
                        cancel: job.cancel.clone(),
                        // Thumbnails do not hold on to the whole image.
                        limit: if job.key.1 == 0 { LIMIT } else { 0 },
                    };
                    let outcome = load(&job.key, runner).map(Arc::new);
                    q = queue.lock().unwrap();
                    if q.finish(&job, &outcome) {
                        // Holding the lock keeps results in order with `forget`.
                        let Job { id, key, .. } = job;
                        if !notify(Loaded { id, key, outcome }) {
                            return;
                        }
                    }
                    // A free worker may now allow a preload.
                    wake.notify_all();
                }
            });
        }
        Loader(shared)
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.0.lock().unwrap()
    }

    pub fn want(&self, current: Option<Key>, shown: bool, preload: Vec<Key>) {
        self.queue().want(current, shown, preload);
        self.0.1.notify_all();
    }

    pub fn get(&self, path: &Path, side: u32) -> Option<Outcome> {
        self.queue().cache.get(&(path.into(), side)).cloned()
    }

    /// Drops what is known about some files, and all jobs. Results with an id
    /// below the returned one are out of date.
    pub fn forget(&self, gone: impl Fn(&Key) -> bool) -> u64 {
        let mut queue = self.queue();
        queue.forget(&gone);
        queue.next_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{Frame, decode};
    use image::RgbaImage;
    use std::time::Duration;

    fn picture(bytes: u32) -> Outcome {
        let image = RgbaImage::new(bytes / 4, 1);
        Ok(Arc::new(Picture {
            frame: Frame::new(image, Duration::ZERO),
            plays: None,
            incomplete: false,
            size: (bytes / 4, 1),
            about: Default::default(),
        }))
    }

    fn want(q: &mut Queue, current: &str, preload: &[&str]) {
        let preload = preload.iter().map(|p| key(p)).collect();
        q.want(Some(key(current)), false, preload);
    }

    fn key(path: &str) -> Key {
        (path.into(), 0)
    }

    fn cached(q: &Queue) -> Vec<&str> {
        let names = q.cache.keys().map(|k| k.0.to_str().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    #[test]
    fn current_first_alone_and_one_worker_kept_free() {
        let mut q = Queue::new(3, 1000);
        want(&mut q, "a", &["b", "c", "d"]);
        let a = q.start().unwrap();
        assert_eq!(a.key, key("a"));
        assert!(q.start().is_none(), "no preload beside the current file");
        q.finish(&a, &picture(4));
        let [b, c] = [q.start().unwrap(), q.start().unwrap()];
        assert_eq!([&b.key, &c.key], [&key("b"), &key("c")]);
        assert!(q.start().is_none(), "the last worker must stay free");
        want(&mut q, "z", &["b", "c"]);
        assert_eq!(q.start().unwrap().key, key("z"));
    }

    #[test]
    fn only_the_current_file_is_urgent() {
        let mut q = Queue::new(3, 1000);
        want(&mut q, "a", &["b"]);
        let a = q.start().unwrap();
        assert!(a.urgent.load(Ordering::Relaxed));
        want(&mut q, "b", &["a"]);
        assert!(!a.urgent.load(Ordering::Relaxed));
        want(&mut q, "a", &["b"]);
        assert!(a.urgent.load(Ordering::Relaxed));
    }

    #[test]
    fn stale_results_are_dropped() {
        let mut q = Queue::new(3, 1000);
        q.want(None, false, vec![key("a"), key("b")]);
        let [a, b] = [q.start().unwrap(), q.start().unwrap()];
        want(&mut q, "b", &["c"]);
        assert!(a.cancel.load(Ordering::Relaxed));
        assert!(
            !b.cancel.load(Ordering::Relaxed),
            "a preload can become current"
        );
        assert!(!q.finish(&a, &picture(4)));
        assert!(q.finish(&b, &picture(4)));
        assert_eq!(cached(&q), ["b"]);
    }

    #[test]
    fn reloading_ignores_the_decode_under_way() {
        let mut q = Queue::new(3, 1000);
        want(&mut q, "a", &[]);
        let old = q.start().unwrap();
        q.forget(&|k| *k == key("a"));
        want(&mut q, "a", &[]);
        let new = q.start().unwrap();
        assert!(!q.finish(&old, &picture(4)));
        assert!(q.finish(&new, &picture(8)));
        assert_eq!(q.cache[&key("a")].as_ref().unwrap().bytes(), 8);
        assert_eq!(q.busy, 0);
    }

    #[test]
    fn after_a_reload_nothing_wanted_has_an_old_id() {
        let mut q = Queue::new(3, 1000);
        want(&mut q, "a", &["b"]);
        let a = q.start().unwrap();
        q.finish(&a, &picture(4));
        let b = q.start().unwrap();
        q.forget(&|k| *k == key("a"));
        let oldest = q.next_id;
        want(&mut q, "b", &["a"]);
        assert!(!q.finish(&b, &picture(4)));
        assert!(q.start().unwrap().id >= oldest);
    }

    /// Runs every job there is.
    fn work(q: &mut Queue, outcome: &Outcome) {
        while let Some(job) = q.start() {
            q.finish(&job, outcome);
        }
    }

    #[test]
    fn keeps_the_neighbours_and_nothing_else() {
        let mut q = Queue::new(3, 1000);
        for (current, near) in [("b", ["c", "a"]), ("c", ["d", "b"])] {
            want(&mut q, current, &near);
            work(&mut q, &picture(8));
            // The current one stays, as the next step makes it a neighbour.
            q.want(Some(key(current)), true, near.map(key).into());
            assert_eq!(q.cache.len(), 3);
        }
        assert_eq!(cached(&q), ["b", "c", "d"]);
        want(&mut q, "z", &[]);
        work(&mut q, &picture(8));
        assert_eq!(cached(&q), ["z"]);
        q.want(Some(key("z")), true, vec![]);
        assert!(cached(&q).is_empty(), "it has no neighbours");
        assert!(q.start().is_none(), "it is on screen");
    }

    #[test]
    fn thumbnails_stay_to_fill_in_but_images_do_not() {
        let mut q = Queue::new(3, 1000);
        let small = |path: &str| (path.into(), 256);
        q.want(None, false, vec![small("a"), small("b")]);
        work(&mut q, &picture(8));
        want(&mut q, "a", &[]);
        work(&mut q, &picture(8));
        assert_eq!(cached(&q), ["a", "a"]);
        q.want(None, false, vec![(("a").into(), 512)]);
        assert!(q.cache.contains_key(&small("a")) && !q.cache.contains_key(&key("a")));
    }

    #[test]
    fn large_images_are_shown_but_not_kept_or_retried() {
        let mut q = Queue::new(3, 100);
        want(&mut q, "a", &["b"]);
        let job = q.start().unwrap();
        assert!(q.finish(&job, &picture(400)));
        assert!(q.cache.is_empty());
        q.want(Some(key("a")), true, vec![key("b")]);
        assert_eq!(q.start().unwrap().key, key("b"));
        want(&mut q, "a", &[]);
        assert!(q.start().is_some(), "asking again decodes again");
    }

    #[test]
    fn a_failed_preload_counts_once_the_file_is_opened() {
        let mut q = Queue::new(3, 100);
        let failed = Err("too large".into());
        q.want(None, false, vec![key("a"), key("b")]);
        let [a, b] = [q.start().unwrap(), q.start().unwrap()];
        assert!(!q.finish(&a, &failed));
        want(&mut q, "b", &[]);
        assert!(!q.finish(&b, &failed), "opened while it was decoding");
        let b = q.start().unwrap();
        assert!(b.key == key("b") && !b.preload);
        assert!(q.finish(&b, &failed));
        assert!(
            q.cache.is_empty(),
            "it may be repaired before the next visit"
        );
    }

    #[test]
    fn workers_always_deliver_the_current_file() {
        let dir = std::env::temp_dir().join(format!("goz-loader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<_> = (0..6).map(|i| dir.join(format!("{i}.png"))).collect();
        for (i, file) in (1..).zip(&files) {
            RgbaImage::new(i * 40, 40).save(file).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let loader = Loader::new(
            |key, runner| decode(&key.0, runner),
            move |loaded| tx.send(loaded).is_ok(),
        );
        for i in 0..1000 {
            let at = i * 5 % 6;
            let file = &files[at];
            let oldest = loader.forget(|k| k.0 == *file);
            let next = (files[(at + 1) % 6].clone(), 0);
            loader.want(Some((file.clone(), 0)), false, vec![next]);
            // Skipping some leaves jobs to cancel or to turn into preloads.
            if i % 3 == 0 {
                continue;
            }
            loop {
                let loaded = rx.recv_timeout(Duration::from_secs(20));
                let loaded = loaded.expect("a lost job or wakeup");
                if loaded.key.0 == *file && loaded.id >= oldest {
                    assert_eq!(loaded.outcome.unwrap().bytes(), (at + 1) * 40 * 40 * 4);
                    break;
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
