use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::RustyRarError;

/// Cooperative cancellation and pause token shared across worker threads and Tauri commands.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.paused.store(false, Ordering::SeqCst);
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn wait_if_paused(&self) -> Result<(), RustyRarError> {
        while self.is_paused() {
            if self.is_cancelled() {
                return Err(RustyRarError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(35));
        }
        if self.is_cancelled() {
            Err(RustyRarError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn check(&self) -> Result<(), RustyRarError> {
        if self.is_cancelled() {
            Err(RustyRarError::Cancelled)
        } else {
            self.wait_if_paused()
        }
    }
}

/// Live progress snapshot emitted to CLI or Desktop UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub operation: String,
    pub current_file: String,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub elapsed_ms: u64,
    pub eta_ms: Option<u64>,
    pub speed_mb_s: f64,
    pub percent: f64,
    pub paused: bool,
}

/// Between two events there is at least this much time, unless one is important. It is counted from
/// the creation of the tracker too.
pub const MIN_EVENT_GAP: Duration = Duration::from_millis(60);

/// Thread-safe progress tracker with throttled callback emission.
pub struct ProgressTracker {
    operation: String,
    started: Instant,
    files_done: AtomicU64,
    files_total: AtomicU64,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    /// How much of the input is really compressed, and its size, for an encoder that takes data long
    /// before it is done with it; 0 for the others.
    archive_read: AtomicU64,
    archive_size: AtomicU64,
    last_emit_ms: AtomicU64,
    /// Start of the speed window: the time and the bytes done at that time.
    speed_window: std::sync::Mutex<(Instant, u64)>,
    paused: AtomicBool,
    unmarked_files: AtomicU64,
    current_file: std::sync::Mutex<String>,
    callback: Arc<dyn Fn(ProgressEvent) + Send + Sync>,
}

impl ProgressTracker {
    pub fn new(
        operation: impl Into<String>,
        files_total: u64,
        bytes_total: u64,
        callback: impl Fn(ProgressEvent) + Send + Sync + 'static,
    ) -> Self {
        Self {
            operation: operation.into(),
            started: Instant::now(),
            files_done: AtomicU64::new(0),
            files_total: AtomicU64::new(files_total),
            bytes_done: AtomicU64::new(0),
            bytes_total: AtomicU64::new(bytes_total),
            archive_read: AtomicU64::new(0),
            archive_size: AtomicU64::new(0),
            last_emit_ms: AtomicU64::new(0),
            speed_window: std::sync::Mutex::new((Instant::now(), 0)),
            paused: AtomicBool::new(false),
            unmarked_files: AtomicU64::new(0),
            current_file: std::sync::Mutex::new(String::new()),
            callback: Arc::new(callback),
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
        self.maybe_emit(true);
    }

    /// Extracted files that could not get the Mark of the Web of the archive. It is also set when the
    /// extraction fails or is cancelled, because files that were already extracted can remain.
    pub fn unmarked_files(&self) -> u64 {
        self.unmarked_files.load(Ordering::Relaxed)
    }

    pub(crate) fn set_unmarked_files(&self, count: u64) {
        self.unmarked_files.store(count, Ordering::Relaxed);
    }

    pub fn noop(operation: impl Into<String>) -> Self {
        Self::new(operation, 0, 0, |_| {})
    }

    pub fn set_totals(&self, files_total: u64, bytes_total: u64) {
        self.files_total.store(files_total, Ordering::Relaxed);
        self.bytes_total.store(bytes_total, Ordering::Relaxed);
    }

    /// Measure the progress by this position, and not by the bytes that were read.
    pub(crate) fn set_archive_position(&self, read: u64, size: u64) {
        self.archive_read.store(read, Ordering::Relaxed);
        self.archive_size.store(size, Ordering::Relaxed);
        self.maybe_emit(false);
    }

    pub(crate) fn bytes_done(&self) -> u64 {
        self.bytes_done.load(Ordering::Relaxed)
    }

    pub fn set_current_file(&self, name: impl Into<String>) {
        if let Ok(mut guard) = self.current_file.lock() {
            *guard = name.into();
        }
        self.maybe_emit(false);
    }

    pub fn inc_files(&self, delta: u64) {
        self.files_done.fetch_add(delta, Ordering::Relaxed);
        self.maybe_emit(false);
    }

    pub fn inc_bytes(&self, delta: u64) {
        self.bytes_done.fetch_add(delta, Ordering::Relaxed);
        self.maybe_emit(false);
    }

    pub fn finish(&self) {
        self.maybe_emit(true);
    }

    pub fn snapshot(&self) -> ProgressEvent {
        let elapsed = self.started.elapsed();
        let elapsed_ms = elapsed.as_millis() as u64;
        let bytes_done = self.bytes_done.load(Ordering::Relaxed);
        let bytes_total = self.bytes_total.load(Ordering::Relaxed);
        let files_done = self.files_done.load(Ordering::Relaxed);
        let files_total = self.files_total.load(Ordering::Relaxed);
        let speed_mb_s = {
            let mut window = self.speed_window.lock().unwrap_or_else(|e| e.into_inner());
            let (window_start, window_bytes) = *window;
            let wsecs = window_start.elapsed().as_secs_f64();
            let speed = if wsecs > 0.001 {
                ((bytes_done.saturating_sub(window_bytes)) as f64 / (1024.0 * 1024.0)) / wsecs
            } else {
                0.0
            };
            if wsecs >= 1.0 {
                *window = (Instant::now(), bytes_done);
            }
            speed
        };
        let archive_read = self.archive_read.load(Ordering::Relaxed);
        let archive_size = self.archive_size.load(Ordering::Relaxed);
        let percent = if archive_size > 0 {
            ((archive_read as f64 / archive_size as f64) * 100.0).min(100.0)
        } else if bytes_total > 0 {
            ((bytes_done as f64 / bytes_total as f64) * 100.0).min(100.0)
        } else if files_total > 0 {
            ((files_done as f64 / files_total as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        let paused = self.paused.load(Ordering::Relaxed);
        let eta_ms = if archive_size > 0 {
            let left = archive_size.saturating_sub(archive_read) as f64;
            (archive_read > 0).then(|| (elapsed_ms as f64 * left / archive_read as f64) as u64)
        } else if bytes_total > bytes_done && speed_mb_s > 0.01 {
            let remaining = (bytes_total - bytes_done) as f64;
            let bytes_per_sec = speed_mb_s * 1024.0 * 1024.0;
            Some(((remaining / bytes_per_sec) * 1000.0).round() as u64)
        } else {
            None
        };
        let current_file = self
            .current_file
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        ProgressEvent {
            operation: self.operation.clone(),
            current_file,
            files_done,
            files_total,
            bytes_done,
            bytes_total,
            elapsed_ms,
            eta_ms,
            speed_mb_s,
            percent,
            paused,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn maybe_emit(&self, force: bool) {
        let now_ms = self.started.elapsed().as_millis() as u64;
        if !force {
            let prev = self.last_emit_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(prev) < MIN_EVENT_GAP.as_millis() as u64 {
                return;
            }
            if self
                .last_emit_ms
                .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                return;
            }
        }
        (self.callback)(self.snapshot());
    }
}

/// Reader wrapper that tracks processed bytes and aborts promptly on cancellation.
pub struct TrackedReader<'a, R> {
    inner: R,
    tracker: &'a ProgressTracker,
    cancel: &'a CancelToken,
}

impl<'a, R> TrackedReader<'a, R> {
    pub fn new(inner: R, tracker: &'a ProgressTracker, cancel: &'a CancelToken) -> Self {
        Self {
            inner,
            tracker,
            cancel,
        }
    }
}

impl<R: Read> Read for TrackedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.cancel
            .wait_if_paused()
            .map_err(|_| cancelled_io_error())?;
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.tracker.inc_bytes(n as u64);
        }
        Ok(n)
    }
}

/// Reader wrapper that only aborts on cancellation, for data that is not counted as progress.
pub struct CancelReader<'a, R> {
    inner: R,
    cancel: &'a CancelToken,
}

impl<'a, R> CancelReader<'a, R> {
    pub fn new(inner: R, cancel: &'a CancelToken) -> Self {
        Self { inner, cancel }
    }
}

impl<R: Read> Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.cancel
            .wait_if_paused()
            .map_err(|_| cancelled_io_error())?;
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for CancelReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Must not be `ErrorKind::Interrupted`: `io::copy` and `write_all` retry it forever.
fn cancelled_io_error() -> io::Error {
    io::Error::other(RustyRarError::Cancelled)
}

/// Writer wrapper that tracks processed bytes and aborts promptly on cancellation.
pub struct TrackedWriter<'a, W> {
    inner: W,
    tracker: &'a ProgressTracker,
    cancel: &'a CancelToken,
}

impl<'a, W> TrackedWriter<'a, W> {
    pub fn new(inner: W, tracker: &'a ProgressTracker, cancel: &'a CancelToken) -> Self {
        Self {
            inner,
            tracker,
            cancel,
        }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> Write for TrackedWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.cancel
            .wait_if_paused()
            .map_err(|_| cancelled_io_error())?;
        // Not too much at once, as the token is only looked at in between.
        let n = self.inner.write(&buf[..buf.len().min(1024 * 1024)])?;
        if n > 0 {
            self.tracker.inc_bytes(n as u64);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_stops_copies() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let tracker = ProgressTracker::noop("test");
        let mut reader = TrackedReader::new(&b"data"[..], &tracker, &cancel);
        assert!(io::copy(&mut reader, &mut io::sink()).is_err());
        let mut writer = TrackedWriter::new(io::sink(), &tracker, &cancel);
        assert!(writer.write_all(b"data").is_err());
    }

    #[test]
    fn pausing_does_not_cancel_copies() {
        let cancel = CancelToken::new();
        cancel.pause();
        let resume = cancel.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            resume.resume();
        });
        let tracker = ProgressTracker::noop("test");
        let mut reader = TrackedReader::new(&b"data"[..], &tracker, &cancel);
        let started = Instant::now();
        assert_eq!(io::copy(&mut reader, &mut io::sink()).unwrap(), 4);
        assert!(started.elapsed() >= Duration::from_millis(60));
        handle.join().unwrap();
    }
}
