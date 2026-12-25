//! Decodes images in the background, and keeps recent ones.

use crate::{
    decode::{Picture, decode},
    runner::Runner,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

const BUDGET: usize = 512 << 20;

pub type Outcome = Result<Arc<Picture>, String>;

/// A finished decode, sent to the UI thread.
pub struct Loaded {
    pub id: u64,
    pub path: PathBuf,
    pub outcome: Outcome,
}

#[derive(Clone)]
struct Job {
    id: u64,
    path: PathBuf,
    /// Set while it is the current file.
    urgent: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

/// Decides what to decode next and what to keep. Knows nothing of threads.
struct Queue {
    workers: usize,
    budget: usize,
    current: Option<PathBuf>,
    preload: Vec<PathBuf>,
    /// Jobs whose result is still wanted.
    jobs: Vec<Job>,
    /// Workers in use, including those finishing a cancelled job.
    busy: usize,
    next_id: u64,
    /// Finished since the last `want`; not to be started again, even if
    /// the result was too large to keep.
    done: Vec<PathBuf>,
    /// Least recently used first.
    cache: Vec<(PathBuf, Outcome)>,
}

impl Queue {
    fn new(workers: usize, budget: usize) -> Self {
        Queue {
            workers,
            budget,
            current: None,
            preload: Vec::new(),
            jobs: Vec::new(),
            busy: 0,
            next_id: 0,
            done: Vec::new(),
            cache: Vec::new(),
        }
    }

    /// Replaces everything asked for before, cancelling what is left out.
    fn want(&mut self, current: Option<PathBuf>, preload: Vec<PathBuf>) {
        self.current = current;
        self.preload = preload;
        self.done.clear();
        let mut jobs = std::mem::take(&mut self.jobs);
        jobs.retain(|job| self.wanted(&job.path) || cancel(job));
        self.jobs = jobs;
        for job in &self.jobs {
            job.urgent
                .store(self.is_current(&job.path), Ordering::Relaxed);
        }
    }

    fn wanted(&self, path: &Path) -> bool {
        self.current.iter().chain(&self.preload).any(|p| p == path)
    }

    fn is_current(&self, path: &Path) -> bool {
        self.current.as_deref() == Some(path)
    }

    fn start(&mut self) -> Option<Job> {
        let ready = |p: &&PathBuf| {
            !self.done.contains(p)
                && !self.jobs.iter().any(|j| &j.path == *p)
                && !self.cache.iter().any(|(c, _)| c == *p)
        };
        // One worker stays free for whatever the user opens next, and the
        // current file gets the CPU to itself.
        let urgent = self.jobs.iter().any(|j| self.is_current(&j.path));
        let spare = self.busy + 1 < self.workers && !urgent;
        let preload = self.preload.iter().filter(|_| spare);
        let path = self.current.iter().chain(preload).find(ready)?.clone();
        let job = Job {
            id: self.next_id,
            urgent: Arc::new(AtomicBool::new(self.is_current(&path))),
            path,
            cancel: Arc::default(),
        };
        self.next_id += 1;
        self.busy += 1;
        self.jobs.push(job.clone());
        Some(job)
    }

    /// Stores a result, unless the job was cancelled. Returns whether it counts.
    fn finish(&mut self, job: &Job, outcome: &Outcome) -> bool {
        self.busy -= 1;
        let Some(i) = self.jobs.iter().position(|j| j.id == job.id) else {
            return false;
        };
        self.jobs.remove(i);
        self.done.push(job.path.clone());
        self.keep(&job.path, outcome);
        true
    }

    /// Stores a result if there is room, in place of an earlier one.
    fn keep(&mut self, path: &Path, outcome: &Outcome) {
        let old = self.cache.iter().position(|(p, _)| p == path);
        let old = old.map(|i| self.cache.remove(i));
        let size = |o: &Outcome| o.as_ref().map_or(0, |p| p.bytes());
        let mut used: usize = self.cache.iter().map(|(_, o)| size(o)).sum();
        while used + size(outcome) > self.budget {
            let Some(i) = self.cache.iter().position(|(p, _)| !self.wanted(p)) else {
                self.cache.extend(old);
                return;
            };
            used -= size(&self.cache.remove(i).1);
        }
        self.cache.push((path.into(), outcome.clone()));
    }

    fn get(&mut self, path: &Path) -> Option<Outcome> {
        let i = self.cache.iter().position(|(p, _)| p == path)?;
        let entry = self.cache.remove(i);
        let outcome = entry.1.clone();
        self.cache.push(entry);
        Some(outcome)
    }

    fn forget(&mut self, path: &Path) {
        self.cache.retain(|(p, _)| p != path);
        self.jobs.retain(|job| job.path != path || cancel(job));
    }
}

/// Always false, to drop the job from its list.
fn cancel(job: &Job) -> bool {
    job.cancel.store(true, Ordering::Relaxed);
    false
}

pub struct Loader(Arc<(Mutex<Queue>, Condvar)>);

impl Loader {
    /// Workers stop when `notify` returns false.
    pub fn new(notify: impl Fn(Loaded) -> bool + Clone + Send + 'static) -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let workers = cores.saturating_sub(1).max(2);
        let shared = Arc::new((Mutex::new(Queue::new(workers, BUDGET)), Condvar::new()));
        for _ in 0..workers {
            let (shared, notify) = (shared.clone(), notify.clone());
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
                    let outcome = decode(&job.path, runner).map(Arc::new);
                    q = queue.lock().unwrap();
                    if q.finish(&job, &outcome) {
                        // Holding the lock keeps results in order with `forget`.
                        let Job { id, path, .. } = job;
                        if !notify(Loaded { id, path, outcome }) {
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

    pub fn want(&self, current: Option<PathBuf>, preload: Vec<PathBuf>) {
        self.queue().want(current, preload);
        self.0.1.notify_all();
    }

    pub fn get(&self, path: &Path) -> Option<Outcome> {
        self.queue().get(path)
    }

    /// Replaces what is kept of a file, once more of it is known.
    pub fn keep(&self, path: &Path, picture: Picture) {
        self.queue().keep(path, &Ok(Arc::new(picture)));
    }

    /// Drops what is known about a file. Results with an id below the returned
    /// one are out of date.
    pub fn forget(&self, path: &Path) -> u64 {
        let mut queue = self.queue();
        queue.forget(path);
        queue.next_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Frame;
    use image::RgbaImage;
    use std::time::Duration;

    fn picture(bytes: u32) -> Outcome {
        let image = RgbaImage::new(bytes / 4, 1);
        Ok(Arc::new(Picture {
            frames: vec![Arc::new(Frame::new(image, Duration::ZERO))],
            complete: true,
            plays: None,
            incomplete: false,
        }))
    }

    fn want(q: &mut Queue, current: &str, preload: &[&str]) {
        let preload = preload.iter().map(PathBuf::from).collect();
        q.want(Some(current.into()), preload);
    }

    fn cached(q: &Queue) -> Vec<&str> {
        let names = q.cache.iter().map(|(p, _)| p.to_str().unwrap());
        names.collect()
    }

    #[test]
    fn current_first_alone_and_one_worker_kept_free() {
        let mut q = Queue::new(3, 1000);
        want(&mut q, "a", &["b", "c", "d"]);
        let a = q.start().unwrap();
        assert_eq!(a.path, Path::new("a"));
        assert!(q.start().is_none(), "no preload beside the current file");
        q.finish(&a, &picture(4));
        let [b, c] = [q.start().unwrap(), q.start().unwrap()];
        assert_eq!([&b.path, &c.path], ["b", "c"].map(Path::new));
        assert!(q.start().is_none(), "the last worker must stay free");
        want(&mut q, "z", &["b", "c"]);
        assert_eq!(q.start().unwrap().path, Path::new("z"));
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
            q.keep(Path::new("a"), &picture(bytes));
            assert_eq!(q.get(Path::new("a")).unwrap().unwrap().bytes(), kept);
            assert_eq!(q.cache.len(), 1);
        }
    }

    #[test]
    fn stale_results_are_dropped() {
        let mut q = Queue::new(3, 1000);
        q.want(None, vec!["a".into(), "b".into()]);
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
        q.forget(Path::new("a"));
        want(&mut q, "a", &[]);
        let new = q.start().unwrap();
        assert!(!q.finish(&old, &picture(4)));
        assert!(q.finish(&new, &picture(8)));
        assert_eq!(q.get(Path::new("a")).unwrap().unwrap().bytes(), 8);
        assert_eq!(q.busy, 0);
    }

    #[test]
    fn evicts_the_least_recently_used() {
        let mut q = Queue::new(3, 100);
        for name in ["a", "b", "c"] {
            want(&mut q, name, &[]);
            let job = q.start().unwrap();
            q.finish(&job, &picture(32));
        }
        q.get(Path::new("a"));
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
        let loader = Loader::new(move |loaded| tx.send(loaded).is_ok());
        for i in 0..1000 {
            let at = i * 5 % 6;
            let file = &files[at];
            let oldest = loader.forget(file);
            loader.want(Some(file.clone()), vec![files[(at + 1) % 6].clone()]);
            // Skipping some leaves jobs to cancel or to turn into preloads.
            if i % 3 == 0 {
                continue;
            }
            loop {
                let loaded = rx.recv_timeout(Duration::from_secs(20));
                let loaded = loaded.expect("a lost job or wakeup");
                if loaded.path == *file && loaded.id >= oldest {
                    assert_eq!(loaded.outcome.unwrap().bytes(), (at + 1) * 40 * 40 * 4);
                    break;
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
