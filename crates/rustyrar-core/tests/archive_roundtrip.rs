use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    PreviewContent, ProgressTracker, RustyRarError, create_archive, extract_archive, list_archive,
    preview_entry, test_archive,
};
use std::fs;
use std::io::Write;
use tempfile::TempDir;

fn seed_sample_tree(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let sub = root.join("project").join("src");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        sub.join("main.rs"),
        "fn main() {\n    println!(\"hello rustyrar\");\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("project").join("config.json"),
        "{\"name\":\"rustyrar\",\"threads\":4}\n",
    )
    .unwrap();
    // Create a compressible ~128 KB payload
    let large = "RustyRAR multi-threaded compression benchmark line.\n".repeat(2500);
    fs::write(root.join("project").join("log.txt"), large).unwrap();
    vec![root.join("project")]
}

#[test]
fn zip_roundtrip_and_preview() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let archive_path = tmp.path().join("bundle.zip");

    let tracker = ProgressTracker::noop("create");
    let cancel = CancelToken::new();
    let summary = create_archive(
        &CreateOptions {
            inputs,
            output_path: archive_path.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            threads: 4,
        },
        &tracker,
        &cancel,
    )
    .unwrap();
    assert_eq!(summary.files_processed, 3);

    let listing = list_archive(&archive_path, None).unwrap();
    assert_eq!(listing.format, ArchiveFormat::Zip);
    assert_eq!(listing.entry_count, 3);

    let preview = preview_entry(&archive_path, "project/src/main.rs", None).unwrap();
    match preview {
        PreviewContent::Text { text, language, .. } => {
            assert_eq!(language, "rust");
            assert!(text.contains("hello rustyrar"));
        }
        other => panic!("expected text preview, got {other:?}"),
    }

    let out_dir = tmp.path().join("extracted");
    let ex_summary = extract_archive(
        &ExtractOptions {
            archive_path: archive_path.clone(),
            target: ExtractTarget::Custom(out_dir.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        },
        4,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(ex_summary.files_processed, 3);
    assert!(out_dir.join("project/src/main.rs").exists());

    let test_res =
        test_archive(&archive_path, None, &ProgressTracker::noop("test"), &cancel).unwrap();
    assert!(test_res.ok);
    assert_eq!(test_res.files_tested, 3);
}

#[test]
fn zip_aes256_password_protection() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let archive_path = tmp.path().join("secret.zip");
    let cancel = CancelToken::new();

    create_archive(
        &CreateOptions {
            inputs,
            output_path: archive_path.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Fast,
            password: Some("hunter2-aes256".to_owned()),
            threads: 2,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();

    let out_bad = tmp.path().join("bad");
    let err = extract_archive(
        &ExtractOptions {
            archive_path: archive_path.clone(),
            target: ExtractTarget::Custom(out_bad),
            password: Some("wrong-pw".to_owned()),
            selected_entries: vec![],
            overwrite: true,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RustyRarError::InvalidPassword | RustyRarError::PasswordRequired
    ));

    let out_ok = tmp.path().join("ok");
    let ok = extract_archive(
        &ExtractOptions {
            archive_path,
            target: ExtractTarget::Custom(out_ok.clone()),
            password: Some("hunter2-aes256".to_owned()),
            selected_entries: vec![],
            overwrite: true,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(ok.files_processed, 3);
    assert!(out_ok.join("project/config.json").exists());
}

#[test]
fn sevenz_encrypted_and_targz_and_zst_roundtrips() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let cancel = CancelToken::new();

    // 7z with AES-256
    let sz_path = tmp.path().join("pack.7z");
    create_archive(
        &CreateOptions {
            inputs: inputs.clone(),
            output_path: sz_path.clone(),
            format: ArchiveFormat::SevenZ,
            level: CompressionLevel::Normal,
            password: Some("7z-secret".to_owned()),
            threads: 0,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();

    let sz_out = tmp.path().join("sz_out");
    extract_archive(
        &ExtractOptions {
            archive_path: sz_path,
            target: ExtractTarget::Custom(sz_out.clone()),
            password: Some("7z-secret".to_owned()),
            selected_entries: vec![],
            overwrite: true,
        },
        0,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert!(sz_out.join("project/src/main.rs").exists());

    // .tar.gz
    let tgz_path = tmp.path().join("pack.tar.gz");
    create_archive(
        &CreateOptions {
            inputs,
            output_path: tgz_path.clone(),
            format: ArchiveFormat::TarGz,
            level: CompressionLevel::Maximum,
            password: None,
            threads: 0,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();
    let tgz_out = tmp.path().join("tgz_out");
    extract_archive(
        &ExtractOptions {
            archive_path: tgz_path,
            target: ExtractTarget::Custom(tgz_out.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        },
        0,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert!(tgz_out.join("project/log.txt").exists());

    // Single-file .zst
    let single_src = tmp.path().join("single.txt");
    fs::write(&single_src, "zstd frame content".repeat(200)).unwrap();
    let zst_path = tmp.path().join("single.txt.zst");
    create_archive(
        &CreateOptions {
            inputs: vec![single_src],
            output_path: zst_path.clone(),
            format: ArchiveFormat::Zst,
            level: CompressionLevel::Fast,
            password: None,
            threads: 2,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();
    let zst_out = tmp.path().join("zst_out");
    extract_archive(
        &ExtractOptions {
            archive_path: zst_path,
            target: ExtractTarget::Custom(zst_out.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert!(zst_out.join("single.txt").exists());
}

#[test]
fn blocks_zip_slip_malicious_archive() {
    let tmp = TempDir::new().unwrap();
    let evil_zip = tmp.path().join("evil.zip");
    {
        let file = fs::File::create(&evil_zip).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        zw.start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"pwned").unwrap();
        zw.finish().unwrap();
    }

    let dest = tmp.path().join("sandbox");
    let cancel = CancelToken::new();
    let res = extract_archive(
        &ExtractOptions {
            archive_path: evil_zip,
            target: ExtractTarget::Custom(dest),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    );

    assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })));
    assert!(!tmp.path().join("escaped.txt").exists());
}

#[test]
fn cooperative_cancel_aborts_cleanly() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let archive_path = tmp.path().join("cancel.zip");
    let cancel = CancelToken::new();
    cancel.cancel();

    let res = create_archive(
        &CreateOptions {
            inputs,
            output_path: archive_path,
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            threads: 2,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    );
    assert!(matches!(res, Err(RustyRarError::Cancelled)));
}

fn large_cancel_fixture(tmp: &TempDir) -> std::path::PathBuf {
    let input = tmp.path().join("large.bin");
    let mut file = fs::File::create(&input).unwrap();
    let mut state = 0x1234_5678_u32;
    let mut chunk = vec![0u8; 1024 * 1024];
    for _ in 0..64 {
        for byte in &mut chunk {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        file.write_all(&chunk).unwrap();
    }
    input
}

fn assert_midstream_cancel_finishes(
    cancel: CancelToken,
    cancelled_rx: std::sync::mpsc::Receiver<()>,
    run: impl FnOnce(CancelToken, std::sync::mpsc::Sender<Result<(), String>>) + Send + 'static,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let worker_cancel = cancel.clone();
    std::thread::spawn(move || run(worker_cancel, tx));

    // Wait until the progress callback actually triggers cancellation before
    // starting the 2-second abort deadline.
    match cancelled_rx.recv_timeout(std::time::Duration::from_secs(30)) {
        Ok(()) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            cancel.cancel();
            panic!("operation did not trigger mid-file cancellation within 30 seconds")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            match rx.recv_timeout(std::time::Duration::from_secs(2)) {
                Ok(Ok(())) => {
                    panic!("operation finished successfully before cancellation was triggered")
                }
                Ok(Err(message)) => {
                    panic!("operation stopped before cancellation was triggered: {message}")
                }
                Err(err) => {
                    panic!("cancellation signal dropped and worker did not report result: {err}")
                }
            }
        }
    }

    match rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(Ok(())) => assert!(cancel.is_cancelled()),
        Ok(Err(message)) => panic!("operation returned unexpected result: {message}"),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            cancel.cancel();
            panic!("operation did not finish within 2 seconds after cancellation")
        }
        Err(err) => panic!("operation worker stopped without a result: {err}"),
    }
}

fn midstream_cancel_tracker(
    operation: &str,
    cancel: &CancelToken,
) -> (ProgressTracker, std::sync::mpsc::Receiver<()>) {
    let (cancelled_tx, cancelled_rx) = std::sync::mpsc::sync_channel(1);
    let callback_cancel = cancel.clone();
    let tracker = ProgressTracker::new(operation, 1, 64 * 1024 * 1024, move |event| {
        if event.bytes_done >= 1024 * 1024 && !callback_cancel.is_cancelled() {
            callback_cancel.cancel();
            let _ = cancelled_tx.try_send(());
        }
    });
    (tracker, cancelled_rx)
}

#[test]
fn cancelling_mid_file_during_zip_creation_finishes_promptly() {
    let tmp = TempDir::new().unwrap();
    let input = large_cancel_fixture(&tmp);
    let output = tmp.path().join("cancel.zip");
    let cancel = CancelToken::new();
    let (tracker, cancelled_rx) = midstream_cancel_tracker("create", &cancel);

    assert_midstream_cancel_finishes(cancel, cancelled_rx, move |worker_cancel, tx| {
        let result = create_archive(
            &CreateOptions {
                inputs: vec![input],
                output_path: output,
                format: ArchiveFormat::Zip,
                level: CompressionLevel::Store,
                password: None,
                threads: 0,
            },
            &tracker,
            &worker_cancel,
        );
        let result = match result {
            Err(RustyRarError::Cancelled) => Ok(()),
            other => Err(format!("expected Cancelled, got {other:?}")),
        };
        let _ = tx.send(result);
    });
}

#[test]
fn cancelling_mid_file_during_tar_gz_creation_finishes_promptly() {
    let tmp = TempDir::new().unwrap();
    let input = large_cancel_fixture(&tmp);
    let output = tmp.path().join("cancel.tar.gz");
    let cancel = CancelToken::new();
    let (tracker, cancelled_rx) = midstream_cancel_tracker("create", &cancel);

    assert_midstream_cancel_finishes(cancel, cancelled_rx, move |worker_cancel, tx| {
        let result = create_archive(
            &CreateOptions {
                inputs: vec![input],
                output_path: output,
                format: ArchiveFormat::TarGz,
                level: CompressionLevel::Normal,
                password: None,
                threads: 0,
            },
            &tracker,
            &worker_cancel,
        );
        let result = match result {
            Err(RustyRarError::Cancelled) => Ok(()),
            other => Err(format!("expected Cancelled, got {other:?}")),
        };
        let _ = tx.send(result);
    });
}

#[test]
fn cancelling_mid_file_during_tar_gz_extraction_finishes_promptly() {
    let tmp = TempDir::new().unwrap();
    let input = large_cancel_fixture(&tmp);
    let archive = tmp.path().join("large.tar.gz");
    create_archive(
        &CreateOptions {
            inputs: vec![input],
            output_path: archive.clone(),
            format: ArchiveFormat::TarGz,
            level: CompressionLevel::Store,
            password: None,
            threads: 0,
        },
        &ProgressTracker::noop("create fixture"),
        &CancelToken::new(),
    )
    .unwrap();

    let cancel = CancelToken::new();
    let (tracker, cancelled_rx) = midstream_cancel_tracker("extract", &cancel);
    let output = tmp.path().join("extracted");

    assert_midstream_cancel_finishes(cancel, cancelled_rx, move |worker_cancel, tx| {
        let result = extract_archive(
            &ExtractOptions {
                archive_path: archive,
                target: ExtractTarget::Custom(output),
                password: None,
                selected_entries: vec![],
                overwrite: true,
            },
            1,
            &tracker,
            &worker_cancel,
        );
        let result = match result {
            Err(RustyRarError::Cancelled) => Ok(()),
            other => Err(format!("expected Cancelled, got {other:?}")),
        };
        let _ = tx.send(result);
    });
}

#[test]
fn pause_resume_and_eta_snapshot_work() {
    let cancel = CancelToken::new();
    let tracker = ProgressTracker::new("extract", 2, 1024 * 1024 * 10, |_| {});
    tracker.inc_bytes(1024 * 1024 * 2);
    let snap_active = tracker.snapshot();
    assert!(!snap_active.paused);

    cancel.pause();
    tracker.set_paused(true);
    assert!(cancel.is_paused());
    assert!(tracker.snapshot().paused);

    let c2 = cancel.clone();
    let h = std::thread::spawn(move || c2.wait_if_paused());
    std::thread::sleep(std::time::Duration::from_millis(60));
    cancel.resume();
    tracker.set_paused(false);
    assert!(h.join().unwrap().is_ok());
    assert!(!tracker.snapshot().paused);
}
