use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    MIN_EVENT_GAP, NameEncoding, PreviewContent, ProgressTracker, RustyRarError, VolumeKind,
    add_entries_to_archive, archive_folder_stem, create_archive, extract_archive, list_archive,
    list_archive_with, preview_entry, preview_entry_with, resolve_volume_set, save_with_utf8_names,
    test_archive,
};
use std::fs;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tempfile::TempDir;

/// Longer than the time without progress events that every tracker keeps between two of them.
const GAP: Duration = MIN_EVENT_GAP.saturating_mul(2);

fn seed_sample_tree(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let sub = root.join("project").join("src");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("main.rs"), "fn main() {\n    println!(\"hello rustyrar\");\n}\n").unwrap();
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
            volume_size: None,
            overwrite: true,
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
            name_encoding: NameEncoding::Auto,
        },
        4,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(ex_summary.files_processed, 3);
    assert!(out_dir.join("project/src/main.rs").exists());

    let test_res = test_archive(&archive_path, None, &ProgressTracker::noop("test"), &cancel).unwrap();
    assert!(test_res.ok);
    assert_eq!(test_res.files_tested, 3);
}

#[test]
fn add_entries_appends_files_to_existing_zip() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let archive_path = tmp.path().join("bundle.zip");

    create_archive(
        &CreateOptions {
            inputs,
            output_path: archive_path.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            threads: 4,
            volume_size: None,
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &CancelToken::new(),
    )
    .unwrap();

    fs::write(tmp.path().join("extra.txt"), "added later\n").unwrap();
    let summary = add_entries_to_archive(
        &archive_path,
        &[tmp.path().join("extra.txt")],
        CompressionLevel::Normal,
        &ProgressTracker::noop("add"),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(summary.output_path, archive_path);

    let listing = list_archive(&archive_path, None).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(names.contains(&"extra.txt"));
    assert!(names.contains(&"project/src/main.rs"));
    let files = listing.entries.iter().filter(|e| !e.is_dir).count();
    assert_eq!(files, 4);

    let out_dir = tmp.path().join("extracted-after-add");
    extract_archive(
        &ExtractOptions {
            archive_path: archive_path.clone(),
            target: ExtractTarget::Custom(out_dir.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        },
        0,
        &ProgressTracker::noop("extract"),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(out_dir.join("extra.txt")).unwrap(),
        "added later\n"
    );
    assert!(out_dir.join("project/src/main.rs").exists());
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
            volume_size: None,
            overwrite: true,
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
            name_encoding: NameEncoding::Auto,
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
            name_encoding: NameEncoding::Auto,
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
            volume_size: None,
            overwrite: true,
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
            name_encoding: NameEncoding::Auto,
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
            volume_size: None,
            overwrite: true,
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
            name_encoding: NameEncoding::Auto,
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
            volume_size: None,
            overwrite: true,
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
            name_encoding: NameEncoding::Auto,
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
            name_encoding: NameEncoding::Auto,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    );

    assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })));
    assert!(!tmp.path().join("escaped.txt").exists());
}

/// Write a ZIP whose names are the given raw bytes, without the UTF-8 flag, as old Windows tools do.
/// The names must have different lengths.
fn write_legacy_zip(path: &std::path::Path, names: &[Vec<u8>], password: Option<&str>) {
    let mut options = zip::write::SimpleFileOptions::default();
    if let Some(pw) = password {
        options = options.with_aes_encryption(zip::AesMode::Aes256, pw);
    }
    let placeholder = |i: usize| char::from(b'A' + i as u8).to_string().repeat(names[i].len());
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (i, name) in names.iter().enumerate() {
        zw.start_file(placeholder(i), options).unwrap();
        zw.write_all(format!("content of {}", name.len()).as_bytes())
            .unwrap();
    }
    let mut bytes = zw.finish().unwrap().into_inner();

    // Put the raw names over the placeholders in the local and central headers.
    for (i, name) in names.iter().enumerate() {
        let mark = placeholder(i).into_bytes();
        let mut replaced = 0;
        while let Some(at) = bytes.windows(mark.len()).position(|w| w == mark) {
            bytes[at..at + mark.len()].copy_from_slice(name);
            replaced += 1;
        }
        assert_eq!(replaced, 2);
    }
    fs::write(path, bytes).unwrap();
}

fn big5(name: &str) -> Vec<u8> {
    encoding_rs::BIG5.encode(name).0.into_owned()
}

#[test]
fn legacy_encoded_zip_names_are_readable_everywhere() {
    // The last byte of "功" in Big5 is a backslash, which must not be taken for a separator.
    let names = [
        "公文/會議紀錄.txt",
        "使用說明.txt",
        "成功",
        "許功蓋的報價單.txt",
    ];
    let raw = names.map(big5);

    for password in [None, Some("secret")] {
        let tmp = TempDir::new().unwrap();
        let archive = tmp.path().join("legacy.zip");
        write_legacy_zip(&archive, &raw, password);

        // Encrypted entries take another path when the password is not known yet.
        for list_password in [None, password] {
            let listing = list_archive(&archive, list_password).unwrap();
            for name in names {
                let entry = listing.entries.iter().find(|e| e.path == name);
                assert!(entry.is_some_and(|e| !e.is_dir), "{name} in {listing:?}");
            }
        }

        let cancel = CancelToken::new();
        let tested =
            test_archive(&archive, password, &ProgressTracker::noop("test"), &cancel).unwrap();
        assert_eq!(tested.files_tested, names.len() as u64);

        let preview = preview_entry(&archive, names[0], password).unwrap();
        assert!(matches!(preview, PreviewContent::Text { .. }));

        let extract = |dest: &str, selected: Vec<String>| {
            let dest = tmp.path().join(dest);
            extract_archive(
                &ExtractOptions {
                    archive_path: archive.clone(),
                    target: ExtractTarget::Custom(dest.clone()),
                    password: password.map(str::to_owned),
                    selected_entries: selected,
                    overwrite: true,
                    name_encoding: NameEncoding::Auto,
                },
                2,
                &ProgressTracker::noop("extract"),
                &cancel,
            )
            .unwrap();
            dest
        };
        let all = extract("all", vec![]);
        for (name, raw) in names.iter().zip(&raw) {
            let content = fs::read_to_string(all.join(name)).unwrap();
            assert_eq!(content, format!("content of {}", raw.len()), "{name}");
        }
        let one = extract("one", vec![names[1].to_owned()]);
        assert!(one.join(names[1]).exists());
        assert!(!one.join(names[2]).exists());
    }
}

#[test]
fn blocks_zip_slip_in_legacy_encoded_names() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("evil.zip");
    write_legacy_zip(&archive, &[big5("..\\逃出去的會議紀錄.txt")], None);

    let res = extract_archive(
        &ExtractOptions {
            archive_path: archive,
            target: ExtractTarget::Custom(tmp.path().join("sandbox")),
            password: None,
            selected_entries: vec![],
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        },
        2,
        &ProgressTracker::noop("extract"),
        &CancelToken::new(),
    );

    assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })));
    assert!(!tmp.path().join("逃出去的會議紀錄.txt").exists());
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
            volume_size: None,
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    );
    assert!(matches!(res, Err(RustyRarError::Cancelled)));
}

#[test]
fn cancel_while_running_is_reported_as_cancelled() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("data.bin");
    fs::write(&input, vec![7u8; 256 * 1024]).unwrap();

    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
        ArchiveFormat::Gz,
        ArchiveFormat::Zst,
    ] {
        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        // Cancels once the only file has been started, so nothing but its reader can notice.
        let tracker = ProgressTracker::new("create", 0, 0, move |ev| {
            if !ev.current_file.is_empty() {
                trigger.cancel();
            }
        });
        // Progress is reported at most once in `MIN_EVENT_GAP`, counted from the creation of the tracker.
        std::thread::sleep(GAP);
        let res = create_archive(
            &CreateOptions {
                inputs: vec![input.clone()],
                output_path: tmp.path().join(format!("out.{}", format.extension())),
                format,
                level: CompressionLevel::Normal,
                password: None,
                threads: 2,
                volume_size: None,
                overwrite: true,
            },
            &tracker,
            &cancel,
        );
        assert!(matches!(res, Err(RustyRarError::Cancelled)), "{format:?}: {res:?}");
    }
}

#[test]
fn existing_archive_is_replaced_only_when_the_new_one_is_complete() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("data.bin");
    fs::write(&input, incompressible_bytes(256 * 1024)).unwrap();

    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
        ArchiveFormat::Gz,
        ArchiveFormat::Zst,
    ] {
        let dir = TempDir::new().unwrap();
        let output = dir.path().join(format!("out.{}", format.extension()));
        fs::write(&output, b"old archive").unwrap();
        let opts = CreateOptions {
            inputs: vec![input.clone()],
            output_path: output.clone(),
            format,
            level: CompressionLevel::Normal,
            password: None,
            threads: 2,
            volume_size: None,
            overwrite: true,
        };

        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        let tracker = ProgressTracker::new("create", 0, 0, move |ev| {
            if !ev.current_file.is_empty() {
                trigger.cancel();
            }
        });
        // Progress is reported at most once in `MIN_EVENT_GAP`, counted from the creation of the tracker.
        std::thread::sleep(GAP);
        let res = create_archive(&opts, &tracker, &cancel);
        assert!(
            matches!(res, Err(RustyRarError::Cancelled)),
            "{format:?}: {res:?}"
        );
        assert_eq!(fs::read(&output).unwrap(), b"old archive", "{format:?}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{format:?}");

        let summary =
            create_archive(&opts, &ProgressTracker::noop("create"), &CancelToken::new()).unwrap();
        assert_eq!(summary.output_path, output);
        test_archive(
            &output,
            None,
            &ProgressTracker::noop("test"),
            &CancelToken::new(),
        )
        .unwrap();
        assert_ne!(fs::read(&output).unwrap(), b"old archive", "{format:?}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{format:?}");
    }
}

#[test]
fn archive_inside_its_own_input_folder_is_not_added_to_itself() {
    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
    ] {
        let tmp = TempDir::new().unwrap();
        let folder = tmp.path().join("folder");
        let name = format!("out.{}", format.extension());
        fs::create_dir_all(folder.join("sub")).unwrap();
        fs::write(folder.join("a.txt"), b"a").unwrap();
        fs::write(folder.join("sub").join(&name), b"same name, other file").unwrap();
        let output = folder.join(&name);

        for _ in 0..2 {
            create_archive(
                &CreateOptions {
                    inputs: vec![folder.clone()],
                    output_path: output.clone(),
                    format,
                    level: CompressionLevel::Normal,
                    password: None,
                    threads: 2,
                    volume_size: None,
                    overwrite: true,
                },
                &ProgressTracker::noop("create"),
                &CancelToken::new(),
            )
            .unwrap();
        }

        let listing = list_archive(&output, None).unwrap();
        let mut files: Vec<_> = listing
            .entries
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        files.sort();
        assert_eq!(
            files,
            ["folder/a.txt".to_owned(), format!("folder/sub/{name}")],
            "{format:?}"
        );
    }
}

#[test]
fn split_archive_keeps_an_input_file_with_its_base_name() {
    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
    ] {
        let tmp = TempDir::new().unwrap();
        let folder = tmp.path().join("folder");
        let name = format!("out.{}", format.extension());
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(&name), b"not replaced by the parts").unwrap();

        let summary = create_archive(
            &CreateOptions {
                inputs: vec![folder.clone()],
                output_path: folder.join(&name),
                format,
                level: CompressionLevel::Normal,
                password: None,
                threads: 2,
                volume_size: Some(4096),
                overwrite: true,
            },
            &ProgressTracker::noop("create"),
            &CancelToken::new(),
        )
        .unwrap();

        let listing = list_archive(&summary.output_path, None).unwrap();
        assert!(
            listing
                .entries
                .iter()
                .any(|e| e.path == format!("folder/{name}")),
            "{format:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn replacing_an_archive_keeps_its_mode_and_symlink() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let real = tmp.path().join("real.zip");
    let link = tmp.path().join("link.zip");
    fs::write(&real, b"old archive").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&real, &link).unwrap();

    create_archive(
        &CreateOptions {
            inputs,
            output_path: link.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            threads: 2,
            volume_size: None,
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &CancelToken::new(),
    )
    .unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_ne!(fs::read(&real).unwrap(), b"old archive");
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[cfg(unix)]
#[test]
fn new_archive_is_created_through_a_dangling_symlink() {
    let tmp = TempDir::new().unwrap();
    let inputs = seed_sample_tree(tmp.path());
    let link = tmp.path().join("link.zip");
    std::os::unix::fs::symlink("real/new.zip", &link).unwrap();

    create_archive(
        &CreateOptions {
            inputs,
            output_path: link.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            threads: 2,
            volume_size: None,
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &CancelToken::new(),
    )
    .unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(tmp.path().join("real/new.zip").is_file());
}

#[test]
fn extraction_cancel_leaves_no_partial_files() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("big.bin");
    let size = 64 * 1024 * 1024u64;
    fs::write(&input, vec![7u8; size as usize]).unwrap();

    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
        ArchiveFormat::Gz,
        ArchiveFormat::Zst,
    ] {
        let cancel = CancelToken::new();
        let archive_path = tmp.path().join(format!("big.{}", format.extension()));
        create_archive(
            &CreateOptions {
                inputs: vec![input.clone()],
                output_path: archive_path.clone(),
                format,
                level: CompressionLevel::Normal,
                password: None,
                threads: 1,
                volume_size: None,
                overwrite: true,
            },
            &ProgressTracker::noop("create"),
            &cancel,
        )
        .unwrap();

        let out_dir = tmp.path().join(format!("out_{:?}", format));
        let expected = out_dir.join("big.bin");

        let cancel2 = CancelToken::new();
        let trigger = cancel2.clone();
        let bytes_at_cancel = Arc::new(AtomicU64::new(0));
        let fired = bytes_at_cancel.clone();
        // Progress callbacks are throttled. Sleeping longer than that before the start,
        // and again in the callback before any byte is written, makes the first write report
        // progress however fast the machine is.
        let tracker = ProgressTracker::new("extract", 0, 0, move |ev| {
            if ev.bytes_done == 0 {
                std::thread::sleep(GAP);
            } else if ev.files_done == 0 {
                fired.store(ev.bytes_done, Ordering::SeqCst);
                trigger.cancel();
            }
        });
        std::thread::sleep(GAP);

        let res = extract_archive(
            &ExtractOptions {
                archive_path: archive_path.clone(),
                target: ExtractTarget::Custom(out_dir.clone()),
                password: None,
                selected_entries: vec![],
                overwrite: true,
                name_encoding: NameEncoding::Auto,
            },
            1,
            &tracker,
            &cancel2,
        );

        // Without a cancel in the middle of the write, the checks below prove nothing.
        let written = bytes_at_cancel.load(Ordering::SeqCst);
        assert!(
            written > 0 && written < size,
            "{format:?}: cancel did not fire mid-write ({written} of {size} bytes)"
        );
        assert!(matches!(res, Err(RustyRarError::Cancelled)), "{format:?}: {res:?}");

        // The single extracted file must not be left behind (partially or fully).
        assert!(
            !expected.exists(),
            "{format:?}: partial file left behind at {}",
            expected.display()
        );
    }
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

#[test]
fn multivolume_zip_7z_and_tarzst_roundtrips() {
    let tmp = TempDir::new().unwrap();
    // Build a less-compressible payload (~96 KB deterministic pseudo-random bytes) so compressed
    // archives span at least 4 volumes at 16 KB per volume.
    let src_dir = tmp.path().join("dataset");
    fs::create_dir_all(src_dir.join("nested")).unwrap();
    let mut blob = Vec::with_capacity(96 * 1024);
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    for _ in 0..(96 * 1024) {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        blob.push((state >> 33) as u8);
    }
    fs::write(src_dir.join("payload.bin"), &blob).unwrap();
    fs::write(src_dir.join("nested/readme.txt"), "Hello from split archive!\n").unwrap();
    let inputs = vec![src_dir];
    let cancel = CancelToken::new();

    // 1. Encrypted multi-volume .zip (.zip.001, .zip.002, ...)
    let zip_base = tmp.path().join("bundle.zip");
    let zip_sum = create_archive(
        &CreateOptions {
            inputs: inputs.clone(),
            output_path: zip_base,
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            password: Some("split-zip-pw".to_owned()),
            threads: 2,
            volume_size: Some(16 * 1024),
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();
    assert!(zip_sum.volume_count >= 4, "expected >=4 volumes, got {}", zip_sum.volume_count);
    assert!(zip_sum.output_path.ends_with("bundle.zip.001"));
    let zip_part2 = tmp.path().join("bundle.zip.002");
    assert!(zip_part2.is_file());

    // Listing, previewing, testing, and ToFolder extraction starting from middle part (.002)!
    let zip_list = list_archive(&zip_part2, Some("split-zip-pw")).unwrap();
    assert_eq!(zip_list.volume_count, zip_sum.volume_count);
    assert_eq!(zip_list.entry_count, 2);

    let prev = preview_entry(&zip_part2, "dataset/nested/readme.txt", Some("split-zip-pw")).unwrap();
    assert!(matches!(prev, PreviewContent::Text { text, .. } if text.contains("split archive")));

    let test_ok = test_archive(
        &zip_part2,
        Some("split-zip-pw"),
        &ProgressTracker::noop("test"),
        &cancel,
    )
    .unwrap();
    assert!(test_ok.ok);
    assert_eq!(test_ok.files_tested, 2);

    extract_archive(
        &ExtractOptions {
            archive_path: zip_part2,
            target: ExtractTarget::ToFolder,
            password: Some("split-zip-pw".to_owned()),
            selected_entries: vec![],
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(
        fs::read(tmp.path().join("bundle/dataset/payload.bin")).unwrap(),
        blob
    );

    // 2. Encrypted multi-volume .7z (.7z.001, .7z.002, ...) — verifies backward seek to byte 0!
    let sz_base = tmp.path().join("pack.7z");
    let sz_sum = create_archive(
        &CreateOptions {
            inputs: inputs.clone(),
            output_path: sz_base,
            format: ArchiveFormat::SevenZ,
            level: CompressionLevel::Fast,
            password: Some("split-7z-pw".to_owned()),
            threads: 0,
            volume_size: Some(16 * 1024),
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();
    assert!(sz_sum.volume_count >= 4);
    assert!(sz_sum.output_path.ends_with("pack.7z.001"));
    let sz_part3 = tmp.path().join("pack.7z.003");
    assert!(sz_part3.is_file());

    let sz_list = list_archive(&sz_part3, Some("split-7z-pw")).unwrap();
    assert_eq!(sz_list.volume_count, sz_sum.volume_count);
    let sz_out = tmp.path().join("sz_extracted");
    extract_archive(
        &ExtractOptions {
            archive_path: sz_part3,
            target: ExtractTarget::Custom(sz_out.clone()),
            password: Some("split-7z-pw".to_owned()),
            selected_entries: vec![],
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        },
        0,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(fs::read(sz_out.join("dataset/payload.bin")).unwrap(), blob);

    // 3. Multi-volume .tar.zst (.tar.zst.001, .tar.zst.002, ...)
    let tzst_base = tmp.path().join("backup.tar.zst");
    let tzst_sum = create_archive(
        &CreateOptions {
            inputs,
            output_path: tzst_base,
            format: ArchiveFormat::TarZst,
            level: CompressionLevel::Fast,
            password: None,
            threads: 2,
            volume_size: Some(16 * 1024),
            overwrite: true,
        },
        &ProgressTracker::noop("create"),
        &cancel,
    )
    .unwrap();
    assert!(tzst_sum.volume_count >= 4);
    let tzst_out = tmp.path().join("tzst_extracted");
    extract_archive(
        &ExtractOptions {
            archive_path: tmp.path().join("backup.tar.zst.002"),
            target: ExtractTarget::Custom(tzst_out.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        },
        2,
        &ProgressTracker::noop("extract"),
        &cancel,
    )
    .unwrap();
    assert_eq!(fs::read(tzst_out.join("dataset/payload.bin")).unwrap(), blob);
}

#[test]
fn multivolume_rar_resolution_missing_parts_and_folder_stems() {
    let tmp = TempDir::new().unwrap();

    assert_eq!(archive_folder_stem(std::path::Path::new("backup.7z.001")), "backup");
    assert_eq!(archive_folder_stem(std::path::Path::new("bundle.zip.003")), "bundle");
    assert_eq!(archive_folder_stem(std::path::Path::new("data.tar.gz.001")), "data");
    assert_eq!(archive_folder_stem(std::path::Path::new("movie.part1.rar")), "movie");
    assert_eq!(archive_folder_stem(std::path::Path::new("movie.part02.rar")), "movie");
    assert_eq!(archive_folder_stem(std::path::Path::new("legacy.r00")), "legacy");

    // Simulate a 3-part `.part1.rar`..`.part3.rar` set on disk and resolve via `.part2.rar`.
    fs::write(tmp.path().join("film.part1.rar"), vec![1u8; 100]).unwrap();
    fs::write(tmp.path().join("film.part2.rar"), vec![2u8; 100]).unwrap();
    fs::write(tmp.path().join("film.part3.rar"), vec![3u8; 50]).unwrap();
    let set = resolve_volume_set(&tmp.path().join("film.part2.rar")).unwrap();
    assert_eq!(set.kind, VolumeKind::RarMultipart);
    assert_eq!(set.volume_count(), 3);
    assert_eq!(set.total_size, 250);
    assert!(set.first_volume.ends_with("film.part1.rar"));

    // Deleting part2 while part3 exists must report the missing intermediate volume.
    fs::remove_file(tmp.path().join("film.part2.rar")).unwrap();
    let err = resolve_volume_set(&tmp.path().join("film.part1.rar")).unwrap_err();
    assert!(err.to_string().contains("film.part2.rar"));
}

/// Bytes that do not compress on their own, the same on every run.
fn incompressible_bytes(len: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

#[test]
fn sevenz_compression_level_is_applied() {
    let tmp = TempDir::new().unwrap();
    let cancel = CancelToken::new();

    // The second half repeats the first one 1.125 MiB later. The 1 MiB dictionary of `Fast` cannot
    // reach that far back, the larger dictionary of `Maximum` can.
    let half = incompressible_bytes(1152 * 1024);
    let data = [half.as_slice(), half.as_slice()].concat();
    let src = tmp.path().join("repeat.bin");
    fs::write(&src, &data).unwrap();

    let pack = |level: CompressionLevel, name: &str| -> u64 {
        let archive_path = tmp.path().join(format!("{name}.7z"));
        create_archive(
            &CreateOptions {
                inputs: vec![src.clone()],
                output_path: archive_path.clone(),
                format: ArchiveFormat::SevenZ,
                level,
                password: None,
                threads: 0,
                volume_size: None,
                overwrite: true,
            },
            &ProgressTracker::noop("create"),
            &cancel,
        )
        .unwrap();

        let out_dir = tmp.path().join(format!("{name}_out"));
        extract_archive(
            &ExtractOptions {
                archive_path: archive_path.clone(),
                target: ExtractTarget::Custom(out_dir.clone()),
                password: None,
                selected_entries: vec![],
                overwrite: true,
                name_encoding: NameEncoding::Auto,
            },
            0,
            &ProgressTracker::noop("extract"),
            &cancel,
        )
        .unwrap();
        assert!(
            fs::read(out_dir.join("repeat.bin")).unwrap() == data,
            "{name} archive did not extract to the same bytes"
        );
        fs::metadata(&archive_path).unwrap().len()
    };

    // `Store` has no size to check, it only has to write an archive that extracts again.
    pack(CompressionLevel::Store, "store");
    let fast = pack(CompressionLevel::Fast, "fast");
    let normal = pack(CompressionLevel::Normal, "normal");
    let maximum = pack(CompressionLevel::Maximum, "maximum");

    let len = data.len() as u64;
    assert!(fast > len * 9 / 10, "fast looked back too far: {fast}");
    assert!(normal < len * 6 / 10, "normal missed the repeat: {normal}");
    assert!(
        maximum < len * 6 / 10,
        "maximum missed the repeat: {maximum}"
    );
}

#[test]
fn sevenz_level_maps_to_lzma2_preset() {
    assert_eq!(CompressionLevel::Store.sevenz_level(), 0);
    assert_eq!(CompressionLevel::Fast.sevenz_level(), 1);
    assert_eq!(CompressionLevel::Normal.sevenz_level(), 5);
    assert_eq!(CompressionLevel::Maximum.sevenz_level(), 9);

}

/// Every format must pass the "downloaded from the internet" mark on, without the address in it.
#[cfg(windows)]
#[test]
fn extracted_files_keep_the_mark_of_the_web() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("setup.exe");
    fs::write(&src, b"not really a program").unwrap();
    let stream = |path: &std::path::Path| fs::read_to_string(format!("{}:Zone.Identifier", path.display()));

    for (name, format) in [
        ("a.zip", ArchiveFormat::Zip),
        ("a.7z", ArchiveFormat::SevenZ),
        ("a.tar", ArchiveFormat::Tar),
        ("a.tar.gz", ArchiveFormat::TarGz),
        ("a.tar.zst", ArchiveFormat::TarZst),
        ("setup.exe.gz", ArchiveFormat::Gz),
        ("setup.exe.zst", ArchiveFormat::Zst),
    ] {
        let archive = dir.path().join(name);
        let tracker = ProgressTracker::new("t", 0, 0, |_| {});
        create_archive(
            &CreateOptions {
                inputs: vec![src.clone()],
                output_path: archive.clone(),
                format,
                level: CompressionLevel::Fast,
                password: None,
                threads: 1,
                volume_size: None,
                overwrite: true,
            },
            &tracker,
            &CancelToken::new(),
        )
        .unwrap();

        let extract = |to: &str| {
            let out = dir.path().join(format!("{name}-{to}"));
            let opts = ExtractOptions {
                archive_path: archive.clone(),
                target: ExtractTarget::Custom(out.clone()),
                password: None,
                selected_entries: Vec::new(),
                overwrite: false,
                name_encoding: NameEncoding::Auto,
            };
            extract_archive(&opts, 1, &ProgressTracker::new("t", 0, 0, |_| {}), &CancelToken::new()).unwrap();
            out.join("setup.exe")
        };

        assert!(stream(&extract("local")).is_err(), "{name}: a local archive has no mark");

        fs::write(
            format!("{}:Zone.Identifier", archive.display()),
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.test/private\r\n",
        )
        .unwrap();
        let file = extract("web");
        assert_eq!(stream(&file).unwrap(), "[ZoneTransfer]\r\nZoneId=3\r\n", "{name}");
        assert_eq!(fs::read(&file).unwrap(), b"not really a program");
    }
}

/// "会議録.txt" and "桜の気持ち.txt" as a computer with Unicode-At-On (Big5-UAO) stored them.
const UAO_NAMES: [(&[u8], &str); 2] = [
    (b"\x85\xD1\xC4\xB3\x93\xF7.txt", "会議録.txt"),
    (b"\x92Q\xC7U\x92n\xAB\xF9\xC7H.txt", "桜の気持ち.txt"),
];

#[test]
fn chosen_name_encoding_is_used_everywhere() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("uao.zip");
    write_legacy_zip(&archive, &UAO_NAMES.map(|(raw, _)| raw.to_vec()), None);

    let listing = list_archive_with(&archive, None, NameEncoding::Big5Uao).unwrap();
    assert_eq!(listing.name_encoding, Some(NameEncoding::Big5Uao));
    let paths: Vec<&str> = listing.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, UAO_NAMES.map(|(_, name)| name));

    let out = tmp.path().join("out");
    let opts = ExtractOptions {
        archive_path: archive.clone(),
        target: ExtractTarget::Custom(out.clone()),
        password: None,
        selected_entries: vec![UAO_NAMES[1].1.to_owned()],
        overwrite: false,
        name_encoding: NameEncoding::Big5Uao,
    };
    extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).unwrap();
    assert!(out.join(UAO_NAMES[1].1).is_file());
    assert!(!out.join(UAO_NAMES[0].1).exists());
    preview_entry_with(&archive, UAO_NAMES[0].1, None, NameEncoding::Big5Uao).unwrap();
}

#[test]
fn copy_with_utf8_names_keeps_everything_else() {
    let tmp = TempDir::new().unwrap();
    for (case, password) in [("plain", None), ("secret", Some("pässword"))] {
        let archive = tmp.path().join(format!("{case}.zip"));
        write_legacy_zip(&archive, &UAO_NAMES.map(|(raw, _)| raw.to_vec()), password);
        let before = fs::read(&archive).unwrap();
        let save = |output: &std::path::Path, encoding| {
            let tracker = ProgressTracker::noop("copy");
            save_with_utf8_names(&archive, output, encoding, false, &tracker, &CancelToken::new())
        };

        // The archive itself is never the target.
        assert!(save(&archive, NameEncoding::Big5Uao).is_err());

        let copy = tmp.path().join(format!("{case} copy.zip"));
        #[cfg(windows)]
        fs::write(format!("{}:Zone.Identifier", archive.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        // No password is needed: the encrypted data is copied as it is.
        save(&copy, NameEncoding::Big5Uao).unwrap();
        #[cfg(windows)]
        assert!(
            fs::read_to_string(format!("{}:Zone.Identifier", copy.display())).unwrap().contains("ZoneId=3"),
            "the copy must not lose the Mark of the Web"
        );
        assert_eq!(fs::read(&archive).unwrap(), before);

        // Other tools need the UTF-8 mark, so look at the file and not only at our own reading.
        let mut zip = zip::ZipArchive::new(fs::File::open(&copy).unwrap()).unwrap();
        for (i, (_, name)) in UAO_NAMES.iter().enumerate() {
            let entry = zip.by_index_raw(i).unwrap();
            assert_eq!(entry.name_raw(), name.as_bytes());
        }
        let listing = list_archive(&copy, password).unwrap();
        assert_eq!(listing.name_encoding, None, "every name is marked");

        let out = tmp.path().join(format!("{case} out"));
        let opts = ExtractOptions {
            archive_path: copy,
            target: ExtractTarget::Custom(out.clone()),
            password: password.map(str::to_owned),
            selected_entries: Vec::new(),
            overwrite: false,
            name_encoding: NameEncoding::Auto,
        };
        extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).unwrap();
        for (raw, name) in UAO_NAMES {
            let text = fs::read_to_string(out.join(name)).unwrap();
            assert_eq!(text, format!("content of {}", raw.len()));
        }
    }
}

/// "setup.exe:Zone.Identifier" names the stream that holds the mark of the file before it.
#[cfg(windows)]
#[test]
fn an_entry_cannot_replace_the_mark_of_another_file() {
    use std::io::Write;
    let dir = TempDir::new().unwrap();
    let entries: [(&str, &[u8]); 2] =
        [("setup.exe", b"program"), ("setup.exe:Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=0\r\n")];

    let zip_path = dir.path().join("a.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
    let tar_path = dir.path().join("a.tar");
    let mut tar = tar::Builder::new(fs::File::create(&tar_path).unwrap());
    for (name, data) in entries {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, data).unwrap();
    }
    zip.finish().unwrap();
    tar.into_inner().unwrap();

    for archive in [zip_path, tar_path] {
        fs::write(format!("{}:Zone.Identifier", archive.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        for overwrite in [false, true] {
            let out = dir.path().join(format!("{}-{overwrite}", archive.extension().unwrap().display()));
            let opts = ExtractOptions {
                archive_path: archive.clone(),
                target: ExtractTarget::Custom(out.clone()),
                password: None,
                selected_entries: Vec::new(),
                overwrite,
                name_encoding: NameEncoding::Auto,
            };
            let res = extract_archive(&opts, 1, &ProgressTracker::noop("t"), &CancelToken::new());
            assert!(res.is_err(), "{}", archive.display());
            let file = out.join("setup.exe");
            if file.exists() {
                let mark = fs::read_to_string(format!("{}:Zone.Identifier", file.display())).unwrap();
                assert!(mark.contains("ZoneId=3"), "{mark}");
            }
        }
    }
}

#[test]
fn names_that_become_equal_are_not_extracted_over_each_other() {
    // Big5-UAO has two codes for this character.
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("same.zip");
    write_legacy_zip(&archive, &[b"\x82C.txt".to_vec(), b"\xB8\xAF.txt".to_vec()], None);
    let listing = list_archive_with(&archive, None, NameEncoding::Big5Uao).unwrap();
    assert!(listing.entries.iter().all(|e| e.path == "葛.txt") && listing.entries.len() == 2);

    let extract = |name_encoding, overwrite| {
        let out = tmp.path().join(format!("{name_encoding:?}-{overwrite}"));
        let opts = ExtractOptions {
            archive_path: archive.clone(),
            target: ExtractTarget::Custom(out.clone()),
            password: None,
            selected_entries: Vec::new(),
            overwrite,
            name_encoding,
        };
        let res = extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new());
        (res, fs::read_dir(out).unwrap().count())
    };
    for overwrite in [false, true] {
        let (res, files) = extract(NameEncoding::Big5Uao, overwrite);
        assert!(res.unwrap_err().to_string().contains("葛.txt"));
        assert_eq!(files, 0, "nothing is written");
        let (res, files) = extract(NameEncoding::Cp437, overwrite);
        assert_eq!((res.unwrap().files_processed, files), (2, 2));
    }

    let copy = tmp.path().join("copy.zip");
    let tracker = ProgressTracker::noop("copy");
    assert!(save_with_utf8_names(&archive, &copy, NameEncoding::Big5Uao, false, &tracker, &CancelToken::new()).is_err());
    assert!(!copy.exists());
}

/// Runs `during` when the copy of the first entry starts.
fn save_copy_with(
    archive: &std::path::Path,
    output: &std::path::Path,
    overwrite: bool,
    cancel: &CancelToken,
    during: impl Fn() + Send + Sync + 'static,
) -> (Result<rustyrar_core::OperationSummary, RustyRarError>, u64) {
    let tracker = ProgressTracker::new("copy", 0, 0, move |ev| {
        if !ev.current_file.is_empty() && ev.files_done == 0 {
            during();
        }
    });
    // The first progress event comes after 60 ms.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let res = save_with_utf8_names(archive, output, NameEncoding::Big5Uao, overwrite, &tracker, cancel);
    (res, tracker.snapshot().files_done)
}

#[test]
fn copy_with_utf8_names_stops_inside_an_entry() {
    use std::io::Write;
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("big.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("big.bin", stored).unwrap();
    zip.write_all(&vec![7u8; 4 * 1024 * 1024]).unwrap();
    zip.finish().unwrap();

    let output = tmp.path().join("copy.zip");
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let (res, files) = save_copy_with(&archive, &output, false, &cancel, move || stop.cancel());
    assert!(matches!(res, Err(RustyRarError::Cancelled)), "{res:?}");
    assert_eq!(files, 0, "the entry must not be copied to its end");
    assert!(!output.exists());
}

#[test]
fn copy_with_utf8_names_replaces_a_file_only_when_allowed() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("uao.zip");
    write_legacy_zip(&archive, &UAO_NAMES.map(|(raw, _)| raw.to_vec()), None);
    let output = tmp.path().join("copy.zip");

    // Another program creates the file while the copy is running.
    let other = output.clone();
    let create = move || fs::write(&other, "other").unwrap();
    let (res, _) = save_copy_with(&archive, &output, false, &CancelToken::new(), create);
    assert!(matches!(res, Err(RustyRarError::AlreadyExists(_))), "{res:?}");
    assert_eq!(fs::read(&output).unwrap(), b"other");

    let (res, _) = save_copy_with(&archive, &output, true, &CancelToken::new(), || {});
    res.unwrap();
    assert_eq!(list_archive(&output, None).unwrap().entries.len(), 2);
}

/// "first.exe" is extracted without its mark, then the job stops at "second.exe".
#[cfg(windows)]
#[test]
fn unmarked_files_are_reported_after_an_error_or_a_cancel() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TempDir::new().unwrap();
    let archive = dir.path().join("a.tar");
    let mut tar = tar::Builder::new(fs::File::create(&archive).unwrap());
    for name in ["first.exe", "second.exe"] {
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, &b"data"[..]).unwrap();
    }
    tar.into_inner().unwrap();
    fs::write(format!("{}:Zone.Identifier", archive.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();

    // Progress events are at least 60 ms apart.
    let event_gap = std::time::Duration::from_millis(80);
    for (case, locked, expected) in [("error", true, 1), ("cancel", true, 1), ("marked", false, 0)] {
        let out = dir.path().join(case);
        fs::create_dir(&out).unwrap();
        let first = out.join("first.exe");
        let stream = format!("{}:Zone.Identifier", first.display());
        fs::write(&stream, "old").unwrap();
        // An open stream cannot be written, as on a drive that does not support streams.
        let lock = locked.then(|| fs::OpenOptions::new().read(true).share_mode(0).open(&stream).unwrap());

        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let tracker = ProgressTracker::new("extract", 0, 0, move |ev| {
            if case == "cancel" {
                if ev.current_file == "second.exe" {
                    stop.cancel();
                }
                std::thread::sleep(event_gap);
            }
        });
        std::thread::sleep(event_gap);
        if case != "cancel" {
            // A folder with this name makes the second file fail.
            fs::create_dir(out.join("second.exe")).unwrap();
        }
        let opts = ExtractOptions {
            archive_path: archive.clone(),
            target: ExtractTarget::Custom(out.clone()),
            password: None,
            selected_entries: Vec::new(),
            overwrite: true,
            name_encoding: NameEncoding::Auto,
        };
        let res = extract_archive(&opts, 1, &tracker, &cancel);
        assert_eq!(matches!(res, Err(RustyRarError::Cancelled)), case == "cancel", "{case}: {res:?}");
        assert!(res.is_err(), "{case}");
        assert_eq!(fs::read(&first).unwrap(), b"data");
        assert_eq!(tracker.unmarked_files(), expected, "{case}");
        drop(lock);
    }
}
