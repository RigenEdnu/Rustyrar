//! Cancelling and pausing the creation of an archive when all of the input is read already.

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, MIN_EVENT_GAP, ProgressTracker,
    RustyRarError, create_archive,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Longer than the time without progress events that every tracker keeps between two of them.
const GAP: Duration = MIN_EVENT_GAP.saturating_mul(2);

/// Every format that RustyRAR creates.
const FORMATS: [ArchiveFormat; 7] = [
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
    ArchiveFormat::Gz,
    ArchiveFormat::Zst,
];

fn options(input: &Path, output: &Path, format: ArchiveFormat) -> CreateOptions {
    CreateOptions {
        inputs: vec![input.to_owned()],
        output_path: output.to_owned(),
        format,
        level: CompressionLevel::Maximum,
        password: None,
        threads: 0,
        volume_size: None,
        overwrite: true,
    }
}

/// An input, and an archive that was there before.
fn files(content: &[u8]) -> (TempDir, PathBuf, PathBuf) {
    let folder = TempDir::new().unwrap();
    let (input, output) = (folder.path().join("input"), folder.path().join("archive"));
    fs::write(&input, content).unwrap();
    fs::write(&output, b"old").unwrap();
    (folder, input, output)
}

/// Calls `act` once, as soon as the only file was read to its end.
fn when_read(act: impl Fn() + Send + Sync + 'static) -> ProgressTracker {
    let done = Mutex::new(false);
    let tracker = ProgressTracker::new("create", 0, 0, move |event| {
        let mut done = done.lock().unwrap();
        if event.files_done == 1 && !*done {
            *done = true;
            act();
        }
        // Events are throttled. This way every step gets one.
        thread::sleep(GAP);
    });
    thread::sleep(GAP);
    tracker
}

#[test]
fn a_cancel_after_the_last_byte_was_read_keeps_the_old_archive() {
    for format in FORMATS {
        let (folder, input, output) = files(b"some data");
        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        let tracker = when_read(move || trigger.cancel());
        let result = create_archive(&options(&input, &output, format), &tracker, &cancel);
        assert!(
            matches!(result, Err(RustyRarError::Cancelled)),
            "{format:?}: {result:?}"
        );
        assert_eq!(fs::read(&output).unwrap(), b"old", "{format:?}");
        assert_eq!(
            fs::read_dir(folder.path()).unwrap().count(),
            2,
            "{format:?}"
        );
    }
}

#[test]
fn a_cancel_after_the_last_byte_was_read_removes_the_volumes() {
    for format in FORMATS {
        let (folder, input, output) = files(b"some data");
        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        let tracker = when_read(move || trigger.cancel());
        let mut options = options(&input, &output, format);
        options.volume_size = Some(4096);
        let result = create_archive(&options, &tracker, &cancel);
        assert!(
            matches!(result, Err(RustyRarError::Cancelled)),
            "{format:?}: {result:?}"
        );
        assert_eq!(
            fs::read_dir(folder.path()).unwrap().count(),
            2,
            "{format:?}"
        );
    }
}

#[test]
fn a_pause_after_the_last_byte_was_read_holds_the_archive_back() {
    for format in FORMATS {
        let (_folder, input, output) = files(b"some data");
        let cancel = CancelToken::new();
        let during_pause = Arc::new(Mutex::new(Vec::new()));
        let (trigger, seen, path) = (cancel.clone(), during_pause.clone(), output.clone());
        let tracker = when_read(move || {
            trigger.pause();
            let (trigger, seen, path) = (trigger.clone(), seen.clone(), path.clone());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                *seen.lock().unwrap() = fs::read(path).unwrap();
                trigger.resume();
            });
        });
        create_archive(&options(&input, &output, format), &tracker, &cancel).unwrap();
        assert_eq!(*during_pause.lock().unwrap(), b"old", "{format:?}");
        assert_ne!(fs::read(&output).unwrap(), b"old", "{format:?}");
    }
}

/// The encoder takes in everything at once, and then works on it for a long time.
#[test]
fn a_cancel_interrupts_the_work_of_the_zst_encoder() {
    // Words without an order take the longest.
    let mut seed = 1u32;
    let mut content = Vec::new();
    while content.len() < 6 << 20 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        content.extend(format!("{} ", (seed >> 16) % 20_000).bytes());
    }
    for format in [ArchiveFormat::Zst, ArchiveFormat::TarZst] {
        let (_folder, input, output) = files(&content);
        // How long it takes from the time when all is read, with a cancel then or without one.
        let run = |cancels: bool| {
            let cancel = CancelToken::new();
            let trigger = cancel.clone();
            let read = Arc::new(Mutex::new(None));
            let percent = read.clone();
            let total = content.len() as u64;
            let tracker = ProgressTracker::new("create", 0, 0, move |event| {
                let mut read = percent.lock().unwrap();
                if event.bytes_done == total && read.is_none() {
                    *read = Some((Instant::now(), event.percent));
                    if cancels {
                        trigger.cancel();
                    }
                }
            });
            let result = create_archive(&options(&input, &output, format), &tracker, &cancel);
            let (start, percent) = read.lock().unwrap().unwrap();
            (result, start.elapsed(), percent)
        };
        let (result, cancelled_after, _) = run(true);
        assert!(
            matches!(result, Err(RustyRarError::Cancelled)),
            "{format:?}: {result:?}"
        );
        assert_eq!(fs::read(&output).unwrap(), b"old", "{format:?}");
        let (result, done_after, percent) = run(false);
        result.unwrap();
        assert!(
            cancelled_after < done_after / 3,
            "{cancelled_after:?} of {done_after:?}"
        );
        assert!(
            percent < 50.0,
            "{format:?}: {percent} %, but nearly all is still to do"
        );
    }
}
