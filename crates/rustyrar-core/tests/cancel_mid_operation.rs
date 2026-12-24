use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    ProgressTracker, RustyRarError, create_archive, extract_archive, test_archive,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

/// Longer than the 60 ms throttle in `ProgressTracker`, so the next update always emits.
const EMIT_GAP: Duration = Duration::from_millis(100);
const HANG_TIMEOUT: Duration = Duration::from_secs(20);

/// Runs `op` on its own thread and cancels it right after the first chunk of file data.
fn cancel_mid_file<T, F>(op: F) -> Result<T, RustyRarError>
where
    T: Send + 'static,
    F: FnOnce(&ProgressTracker, &CancelToken) -> Result<T, RustyRarError> + Send + 'static,
{
    let cancel = CancelToken::new();
    let trigger = cancel.clone();
    let tracker = ProgressTracker::new("cancel-test", 0, 0, move |event| {
        if event.bytes_done > 0 {
            trigger.cancel();
        } else {
            thread::sleep(EMIT_GAP);
        }
    });

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        thread::sleep(EMIT_GAP);
        let _ = tx.send(op(&tracker, &cancel));
    });
    rx.recv_timeout(HANG_TIMEOUT)
        .expect("operation hung after cancel")
}

/// 4 MiB, so every format needs several chunks and the cancel lands mid-file.
fn write_payload(dir: &Path) -> PathBuf {
    let path = dir.join("payload.txt");
    fs::write(&path, vec![b'r'; 4 * 1024 * 1024]).unwrap();
    path
}

fn create_options(input: PathBuf, output_path: PathBuf, format: ArchiveFormat) -> CreateOptions {
    CreateOptions {
        inputs: vec![input],
        output_path,
        format,
        level: CompressionLevel::Fast,
        password: None,
        threads: 1,
    }
}

fn build_archive(dir: &Path, name: &str, format: ArchiveFormat) -> PathBuf {
    let output_path = dir.join(name);
    create_archive(
        &create_options(write_payload(dir), output_path.clone(), format),
        &ProgressTracker::noop("create"),
        &CancelToken::new(),
    )
    .unwrap();
    output_path
}

fn assert_extract_cancels(name: &str, format: ArchiveFormat) {
    let tmp = TempDir::new().unwrap();
    let opts = ExtractOptions {
        archive_path: build_archive(tmp.path(), name, format),
        target: ExtractTarget::Custom(tmp.path().join("out")),
        password: None,
        selected_entries: vec![],
        overwrite: true,
    };
    let res = cancel_mid_file(move |tracker, cancel| extract_archive(&opts, 1, tracker, cancel));
    assert!(matches!(res, Err(RustyRarError::Cancelled)), "got {res:?}");
}

#[test]
fn cancel_during_zip_extract() {
    assert_extract_cancels("a.zip", ArchiveFormat::Zip);
}

#[test]
fn cancel_during_targz_extract() {
    assert_extract_cancels("a.tar.gz", ArchiveFormat::TarGz);
}

#[test]
fn cancel_during_zst_create() {
    let tmp = TempDir::new().unwrap();
    let opts = create_options(
        write_payload(tmp.path()),
        tmp.path().join("a.txt.zst"),
        ArchiveFormat::Zst,
    );
    let res = cancel_mid_file(move |tracker, cancel| create_archive(&opts, tracker, cancel));
    assert!(matches!(res, Err(RustyRarError::Cancelled)), "got {res:?}");
}

#[test]
fn cancel_during_zip_test() {
    let tmp = TempDir::new().unwrap();
    let archive = build_archive(tmp.path(), "a.zip", ArchiveFormat::Zip);
    let res = cancel_mid_file(move |tracker, cancel| test_archive(&archive, None, tracker, cancel));
    assert!(matches!(res, Err(RustyRarError::Cancelled)), "got {res:?}");
}
