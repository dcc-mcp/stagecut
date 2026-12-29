//! The native session lives on the capture thread. Nothing on that thread
//! owns the encoder, output files or final report. A stuck driver must not
//! keep the owner of those resources from closing and verifying them.
use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(10);
pub(super) const SHUTDOWN_BUDGET: Duration = Duration::from_millis(750);

pub(super) struct CaptureWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl CaptureWorker {
    pub fn new(stop: Arc<AtomicBool>, handle: JoinHandle<()>) -> Self {
        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn finish(mut self, deadline: Instant) -> Result<bool> {
        self.stop.store(true, Ordering::Release);
        let handle = self.handle.take().expect("worker consumed exactly once");
        // Drop must never retry a timed-out join. The worker owns all its
        // native handles and can only return into its private queue.
        if !exited_by(&handle, deadline) {
            return Ok(false);
        }
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("Capture worker panicked"))?;
        Ok(true)
    }
}

/// Early errors must also cancel capture without an unbounded join.
impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(super) fn startup<T>(
    rx: &Receiver<Result<T>>,
    deadline: Instant,
    interrupted: impl Fn() -> bool,
) -> Result<T> {
    loop {
        if interrupted() {
            bail!("Recording interrupted before first frame");
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("Capture startup timed out before first frame");
        }
        match rx.recv_timeout(POLL.min(remaining)) {
            Ok(_) if interrupted() => bail!("Recording interrupted before first frame"),
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                bail!("Capture worker exited before first frame")
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn exited_by<T>(handle: &JoinHandle<T>, deadline: Instant) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::WaitForSingleObject;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let ms = remaining.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // JoinHandle owns the thread handle for the duration of the wait. Only a
    // signalled handle proves that native thread teardown has also finished.
    unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), ms) == WAIT_OBJECT_0 }
}

#[cfg(not(windows))]
fn exited_by<T>(handle: &JoinHandle<T>, deadline: Instant) -> bool {
    while !handle.is_finished() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(POLL.min(remaining));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn blocked_native_drop_cannot_hold_up_finalization_or_retry_join() {
        use crate::record::timeline::{FrameQueue, Outcome, WorkerExit};
        use std::sync::Mutex;
        let queue = Arc::new(Mutex::new(FrameQueue::default()));
        let writer = queue.clone();
        let (entered, waiting) = channel();
        let (release, blocked) = channel();
        let (exited, done) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = std::thread::spawn(move || {
            // Reproduce an EOF committed before the simulated driver stalls.
            {
                let mut q = writer.lock().unwrap();
                q.observed = 1;
                q.ended_at = Some(Duration::from_secs(7));
                q.sealed = true;
            }
            entered.send(()).unwrap();
            let _ = blocked.recv_timeout(Duration::from_secs(3));
            let _ = exited.send(());
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let worker = CaptureWorker::new(stop.clone(), handle);
        let start = Instant::now();
        let joined = worker.finish(start + Duration::from_millis(20)).unwrap();
        assert!(!joined);
        assert!(stop.load(Ordering::Acquire));
        assert!(start.elapsed() < Duration::from_secs(1));
        let snapshot = std::mem::take(&mut *queue.lock().unwrap());
        let stop = snapshot
            .stop(
                Duration::from_secs(7),
                Some(Duration::from_secs(16)),
                None,
                Some(Duration::from_secs(12)),
            )
            .unwrap();
        let end = snapshot.finish(stop, joined);
        assert_eq!(end.worker, WorkerExit::TeardownTimeout);
        assert_eq!(end.outcome, Outcome::Completed);
        assert_eq!(end.video.frames(18), 126);
        assert!(done.try_recv().is_err());
        release.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn normal_worker_is_joined_and_early_returns_request_stop() {
        let stop = Arc::new(AtomicBool::new(false));
        let handle = std::thread::spawn(|| {});
        assert!(CaptureWorker::new(stop.clone(), handle)
            .finish(Instant::now() + Duration::from_secs(2))
            .unwrap());
        let early = Arc::new(AtomicBool::new(false));
        drop(CaptureWorker::new(early.clone(), std::thread::spawn(|| {})));
        assert!(early.load(Ordering::Acquire));
    }

    #[test]
    fn a_worker_panic_must_not_be_downgraded_to_slow_teardown() {
        let stop = Arc::new(AtomicBool::new(false));
        let worker = CaptureWorker::new(stop, std::thread::spawn(|| panic!("test worker error")));
        assert!(worker
            .finish(Instant::now() + Duration::from_secs(2))
            .is_err());
    }

    #[test]
    fn no_ready_for_stalled_or_interrupted_startup_even_with_a_queued_frame() {
        let (tx, rx) = channel::<Result<usize>>();
        assert!(startup(&rx, Instant::now(), || false).is_err());
        let deadline = Instant::now() + Duration::from_secs(1);
        tx.send(Ok(1)).unwrap();
        assert!(startup(&rx, deadline, || true).is_err());
        assert_eq!(startup(&rx, deadline, || false).unwrap(), 1);
        drop(tx);
        assert!(startup(&rx, deadline, || false).is_err());
    }
}
