//! TH10 shared worker thread handle (`ScriptViewerWorker.cpp`,
//! `ScriptViewerWorker.hpp`).
//!
//! The original stores a Win32 thread handle, thread id, stop/running flags
//! and the no-argument entry callback. `Stop` publishes the stop flags while
//! waiting for the thread, then clears the handle/id/entry. This safe Rust
//! version preserves that protocol with `std::thread`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::{self, JoinHandle};

static NEXT_THREAD_ID: AtomicU32 = AtomicU32::new(1);

pub type WorkerEntry = fn() -> i32;

#[derive(Debug, Default)]
pub struct ScriptViewerWorker {
    pub thread: Option<JoinHandle<i32>>,
    pub thread_id: u32,
    pub stop_requested: bool,
    pub running: bool,
    pub unknown_014: u32,
    pub entry_018: Option<WorkerEntry>,
}

impl ScriptViewerWorker {
    pub fn new() -> Self {
        Self::default()
    }

    /// `ScriptViewerWorkerView::Start`: stop any previous thread, publish the
    /// entry callback/run flags, then launch the thread. The callback context
    /// argument is accepted for the original call shape; target callbacks
    /// read their owner from globals or ignore the context.
    pub fn start(&mut self, _context: usize, entry: WorkerEntry) {
        self.stop();
        self.entry_018 = Some(entry);
        self.running = true;
        self.stop_requested = false;
        self.thread_id = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
        match thread::Builder::new().spawn(entry) {
            Ok(handle) => self.thread = Some(handle),
            Err(_) => {
                self.thread = None;
                self.thread_id = 0;
            }
        }
    }

    /// `ScriptViewerWorkerView::Stop`: when a thread exists, set
    /// stopRequested/running, wait for termination, then clear the handle,
    /// thread id and entry pointer. The stop flag remains set, matching the
    /// target body.
    pub fn stop(&mut self) {
        if let Some(handle) = self.thread.take() {
            self.stop_requested = true;
            self.running = false;
            let _ = handle.join();
            self.thread_id = 0;
            self.entry_018 = None;
        }
    }
}

impl Drop for ScriptViewerWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static RUNS: AtomicUsize = AtomicUsize::new(0);

    fn sample_entry() -> i32 {
        RUNS.fetch_add(1, Ordering::SeqCst);
        7
    }

    #[test]
    fn start_spawns_entry_and_stop_joins_and_clears_handle() {
        let _guard = TEST_LOCK.lock().expect("unexpected unwrap");
        RUNS.store(0, Ordering::SeqCst);
        let mut worker = ScriptViewerWorker::new();
        assert!(worker.thread.is_none());
        assert_eq!(worker.thread_id, 0);
        worker.start(123, sample_entry);
        assert!(worker.running);
        assert!(!worker.stop_requested);
        assert!(worker.entry_018.is_some());
        assert!(worker.thread_id != 0);
        let deadline = Instant::now() + Duration::from_secs(2);
        while RUNS.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(RUNS.load(Ordering::SeqCst), 1);
        worker.stop();
        assert!(worker.thread.is_none());
        assert_eq!(worker.thread_id, 0);
        assert!(worker.entry_018.is_none());
        assert!(!worker.running);
        assert!(worker.stop_requested);
        // Calling Stop without a thread changes nothing.
        worker.stop();
        assert!(worker.stop_requested);
    }

    #[test]
    fn start_replaces_previous_worker_and_keeps_unique_ids() {
        let _guard = TEST_LOCK.lock().expect("unexpected unwrap");
        RUNS.store(0, Ordering::SeqCst);
        let mut worker = ScriptViewerWorker::new();
        worker.start(0, sample_entry);
        let first_id = worker.thread_id;
        worker.start(0, sample_entry);
        let second_id = worker.thread_id;
        assert!(second_id > first_id);
        assert!(worker.running);
        let deadline = Instant::now() + Duration::from_secs(2);
        while RUNS.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(RUNS.load(Ordering::SeqCst), 2);
        worker.stop();
        assert!(worker.thread.is_none());
    }
}
