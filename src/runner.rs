//! Spreads a decoder's work over threads, and tells it when to stop.

use jxl::{
    api::{JxlParallelRunner, JxlParallelRunnerFun},
    error::Result,
};
use std::{
    io,
    panic::resume_unwind,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

#[derive(Clone, Default)]
pub struct Runner {
    /// The user is waiting for this one, so it may use every core.
    pub urgent: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
    /// The most bytes to decode to while not urgent; zero is any number.
    pub limit: usize,
}

impl Runner {
    pub fn accepts(&self, bytes: u64) -> bool {
        self.limit == 0 || bytes <= self.limit as u64 || self.urgent.load(Ordering::Relaxed)
    }
}

impl JxlParallelRunner for Runner {
    fn run(&mut self, num: usize, fun: &JxlParallelRunnerFun<'_>) -> Result<()> {
        self.run_ordered(num, None, fun)
    }

    /// The default leaves `run` out for a single thread, so that background
    /// work could not be cancelled.
    fn run_ordered(
        &mut self,
        num: usize,
        most: Option<usize>,
        fun: &JxlParallelRunnerFun<'_>,
    ) -> Result<()> {
        let next = AtomicUsize::new(0);
        let work = || loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= num {
                return Ok(());
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other("cancelled").into());
            }
            fun(i)?;
        };
        let threads = self.num_threads().min(num).min(most.unwrap_or(num));
        thread::scope(|s| {
            let threads: Vec<_> = (1..threads).map(|_| s.spawn(work)).collect();
            threads.into_iter().fold(work(), |result, thread| {
                result.and(thread.join().unwrap_or_else(|panic| resume_unwind(panic)))
            })
        })
    }

    fn num_threads(&self) -> usize {
        match self.urgent.load(Ordering::Relaxed) {
            true => thread::available_parallelism().map_or(1, usize::from),
            false => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_everything_once_and_survives_panics() {
        for urgent in [false, true] {
            let mut runner = Runner::default();
            runner.urgent.store(urgent, Ordering::Relaxed);
            let done: Vec<_> = (0..50).map(|_| AtomicUsize::new(0)).collect();
            let work = |i: usize| {
                done[i].fetch_add(1, Ordering::Relaxed);
                Ok(())
            };
            runner.run(50, &work).unwrap();
            assert!(done.iter().all(|d| d.load(Ordering::Relaxed) == 1));
            runner.cancel.store(true, Ordering::Relaxed);
            assert!(runner.run_ordered(50, Some(1), &work).is_err());
            runner.cancel.store(false, Ordering::Relaxed);
            assert!(done.iter().all(|d| d.load(Ordering::Relaxed) == 1));
            let result = crate::decode::guard(|| {
                let _ = runner.run(9, &|_| panic!("on purpose"));
                Ok(())
            });
            assert!(result.is_err());
        }
    }
}
