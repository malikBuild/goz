//! Decodes images in the background, and keeps recent ones.

use crate::{decode::Picture, runner::Runner};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

const BUDGET: usize = 512 << 20;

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
    /// Set while it is the current file.
    urgent: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

/// Decides what to decode next and what to keep. Knows nothing of threads.
struct Queue {
    workers: usize,
    budget: usize,
    current: Option<Key>,
    /// Neither started nor kept yet, most urgent first.
    pending: VecDeque<Key>,
    /// Jobs whose result is still wanted.
    jobs: Vec<Job>,
    /// Workers in use, including those finishing a cancelled job.
    busy: usize,
    next_id: u64,
    /// With the time of last use.
    cache: HashMap<Key, (u64, Outcome)>,
    clock: u64,
    /// Whatever was used since then is wanted.
    since: u64,
}

fn size(outcome: &Outcome) -> usize {
    outcome.as_ref().map_or(0, |p| p.bytes())
}

impl Queue {
    fn new(workers: usize, budget: usize) -> Self {
        Queue {
            workers,
            budget,
            current: None,
            pending: VecDeque::new(),
            jobs: Vec::new(),
            busy: 0,
            next_id: 0,
            cache: HashMap::new(),
            clock: 0,
            since: 0,
        }
    }

    /// Replaces everything asked for before, cancelling what is left out.
    fn want(&mut self, current: Option<Key>, preload: Vec<Key>) {
        self.since = self.clock + 1;
        let mut wanted: VecDeque<_> = current.iter().cloned().chain(preload).collect();
        self.jobs
            .retain(|job| wanted.contains(&job.key) || cancel(job));
        self.current = current;
        for job in &self.jobs {
            let urgent = self.is_current(&job.key);
            job.urgent.store(urgent, Ordering::Relaxed);
        }
        wanted.retain(|key| self.get(key).is_none() && !self.jobs.iter().any(|j| j.key == *key));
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
        self.keep(&job.key, outcome);
        true
    }

    /// Stores a result if there is room, in place of an earlier one.
    fn keep(&mut self, key: &Key, outcome: &Outcome) {
        let old = self.cache.get(key).map_or(0, |(_, o)| size(o));
        let used = self.cache.values().map(|(_, o)| size(o)).sum::<usize>();
        let mut used = used - old + size(outcome);
        while used > self.budget {
            let others = self.cache.iter().filter(|(k, _)| *k != key);
            let oldest = others.min_by_key(|(_, (time, _))| *time);
            let Some((oldest, _)) = oldest.filter(|(_, (time, _))| *time < self.since) else {
                return;
            };
            let oldest = oldest.clone();
            used -= self.cache.remove(&oldest).map_or(0, |(_, o)| size(&o));
        }
        self.clock += 1;
        let entry = (self.clock, outcome.clone());
        self.cache.insert(key.clone(), entry);
    }

    fn get(&mut self, key: &Key) -> Option<Outcome> {
        let (time, outcome) = self.cache.get_mut(key)?;
        self.clock += 1;
        *time = self.clock;
        Some(outcome.clone())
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
        let shared = Arc::new((Mutex::new(Queue::new(workers, BUDGET)), Condvar::new()));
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

    pub fn want(&self, current: Option<Key>, preload: Vec<Key>) {
        self.queue().want(current, preload);
        self.0.1.notify_all();
    }

    pub fn get(&self, path: &Path, side: u32) -> Option<Outcome> {
        self.queue().get(&(path.into(), side))
    }

    /// Replaces what is kept of a file, once more of it is known.
    pub fn keep(&self, path: &Path, picture: Picture) {
        let outcome = Ok(Arc::new(picture));
        self.queue().keep(&(path.into(), 0), &outcome);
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
            frames: vec![Arc::new(Frame::new(image, Duration::ZERO))],
            complete: true,
            plays: None,
            incomplete: false,
            size: (bytes / 4, 1),
        }))
    }

    fn want(q: &mut Queue, current: &str, preload: &[&str]) {
        let preload = preload.iter().map(|p| key(p)).collect();
        q.want(Some(key(current)), preload);
    }

    fn key(path: &str) -> Key {
        (path.into(), 0)
    }

    fn cached(q: &Queue) -> Vec<&str> {
        let mut names: Vec<_> = q.cache.iter().map(|(k, (time, _))| (time, k)).collect();
        names.sort_by_key(|(time, _)| *time);
        let names = names.into_iter().map(|(_, k)| k.0.to_str().unwrap());
        names.collect()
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
    fn a_whole_animation_replaces_its_first_frame_if_it_fits() {
        let mut q = Queue::new(3, 100);
        want(&mut q, "a", &[]);
        let job = q.start().unwrap();
        q.finish(&job, &picture(20));
        for (bytes, kept) in [(80, 80), (400, 80)] {
            q.keep(&key("a"), &picture(bytes));
            assert_eq!(q.get(&key("a")).unwrap().unwrap().bytes(), kept);
            assert_eq!(q.cache.len(), 1);
        }
    }

    #[test]
    fn stale_results_are_dropped() {
        let mut q = Queue::new(3, 1000);
        q.want(None, vec![key("a"), key("b")]);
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
        assert_eq!(q.get(&key("a")).unwrap().unwrap().bytes(), 8);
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

    #[test]
    fn many_small_ones_make_way_for_a_large_one() {
        let mut q = Queue::new(3, 100);
        let keys = |side| (0..9).map(move |i| (i.to_string().into(), side));
        for side in [1, 2] {
            q.want(None, keys(side).collect());
            while let Some(job) = q.start() {
                q.finish(&job, &picture(8));
            }
        }
        assert_eq!(q.cache.len(), 12);
        assert!(keys(2).all(|k| q.get(&k).is_some()), "the older ones went");
        want(&mut q, "big", &[]);
        let job = q.start().unwrap();
        q.finish(&job, &picture(80));
        assert_eq!(q.cache.len(), 3);
    }

    #[test]
    fn evicts_the_least_recently_used() {
        let mut q = Queue::new(3, 100);
        for name in ["a", "b", "c"] {
            want(&mut q, name, &[]);
            let job = q.start().unwrap();
            q.finish(&job, &picture(32));
        }
        q.get(&key("a"));
        want(&mut q, "d", &[]);
        let job = q.start().unwrap();
        q.finish(&job, &picture(32));
        assert_eq!(cached(&q), ["c", "a", "d"]);
    }

    #[test]
    fn oversized_images_are_shown_but_not_kept_or_retried() {
        let mut q = Queue::new(3, 100);
        want(&mut q, "a", &[]);
        let job = q.start().unwrap();
        assert!(q.finish(&job, &picture(400)));
        assert!(q.cache.is_empty());
        assert!(q.start().is_none());
        want(&mut q, "a", &[]);
        assert!(q.start().is_some(), "asking again decodes again");
    }

    #[test]
    fn preloads_never_push_out_a_wanted_image() {
        let mut q = Queue::new(4, 100);
        want(&mut q, "a", &["b"]);
        for _ in 0..2 {
            let job = q.start().unwrap();
            q.finish(&job, &picture(80));
        }
        assert_eq!(cached(&q), ["a"]);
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
            loader.want(Some((file.clone(), 0)), vec![next]);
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
