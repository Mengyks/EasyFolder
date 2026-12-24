//! Minimal STA worker pool (docs/02 §1: Shell/COM calls must run on COM-initialized
//! threads, never on the window message / WebView thread).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::cell::Cell;
use std::thread;

thread_local! {
    static IN_STA_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// True when running on one of this pool's COM-initialized STA worker threads.
/// Used to avoid re-queuing nested Shell work into the same pool (self-deadlock).
pub fn in_sta_worker() -> bool {
    IN_STA_WORKER.with(|c| c.get())
}

type Job = Box<dyn FnOnce() + Send + 'static>;

pub struct StaPool {
    senders: Mutex<Vec<Sender<Job>>>,
    next: AtomicUsize,
}

impl StaPool {
    /// Spawns `threads` dedicated STA workers. Each calls `CoInitializeEx(COINIT_APARTMENTTHREADED)`
    /// once and processes jobs in order.
    pub fn new(threads: usize) -> Self {
        let count = threads.max(1);
        let mut senders = Vec::with_capacity(count);
        for i in 0..count {
            let (tx, rx) = mpsc::channel::<Job>();
            let spawned = thread::Builder::new()
                .name(format!("ef-sta-{i}"))
                .spawn(move || {
                    // SAFETY: each thread initializes COM itself before running any Shell job.
                    IN_STA_WORKER.with(|c| c.set(true));
                    unsafe {
                        use windows::Win32::System::Com::{
                            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
                        };
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                        while let Ok(job) = rx.recv() {
                            job();
                        }
                        CoUninitialize();
                    }
                });
            match spawned {
                Ok(_) => senders.push(tx),
                Err(e) => log::error!("failed to spawn STA worker {i}: {e}"),
            }
        }
        Self {
            senders: Mutex::new(senders),
            next: AtomicUsize::new(0),
        }
    }

    pub fn worker_count(&self) -> usize {
        self.senders.lock().map(|s| s.len()).unwrap_or(0)
    }

    /// Queues a job on the next worker (round-robin). Returns false if no worker is available.
    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) -> bool {
        let senders = self.senders.lock().unwrap_or_else(|e| e.into_inner());
        if senders.is_empty() {
            return false;
        }
        let index = self.next.fetch_add(1, Ordering::Relaxed) % senders.len();
        senders[index].send(Box::new(job)).is_ok()
    }

    /// Runs `f` on a worker thread and blocks the caller until the result is ready.
    pub fn execute<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        let queued = self.spawn(move || {
            let _ = tx.send(f());
        });
        if !queued {
            return None;
        }
        rx.recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn executes_jobs_and_returns_results() {
        let pool = StaPool::new(2);
        assert!(pool.worker_count() >= 1);
        let value = pool.execute(|| 40 + 2).unwrap();
        assert_eq!(value, 42);
    }

    #[test]
    fn jobs_are_serialized_per_thread_and_all_run() {
        let pool = Arc::new(StaPool::new(2));
        let hits = Arc::new(AtomicUsize::new(0));
        for _ in 0..10 {
            let hits = Arc::clone(&hits);
            assert!(pool.spawn(move || {
                hits.fetch_add(1, Ordering::SeqCst);
            }));
        }
        for _ in 0..100 {
            if hits.load(Ordering::SeqCst) == 10 {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 10);
    }
}
