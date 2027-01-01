//! Creating an archive with `overwrite: false`: a name that is taken stays as it is.

#[cfg(target_os = "macos")]
mod disk;

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, MIN_EVENT_GAP, OperationSummary,
    ProgressTracker, RustyRarError, create_archive, test_archive,
};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tempfile::TempDir;

/// Longer than the time without progress events that every tracker keeps between two of them.
const GAP: Duration = MIN_EVENT_GAP.saturating_mul(2);

const FORMATS: [ArchiveFormat; 7] = [
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
    ArchiveFormat::Gz,
    ArchiveFormat::Zst,
];

/// An archive of these is split into 3 volumes.
const DATA: usize = 10_000;
const SPLIT: Option<u64> = Some(4096);

/// A folder with the input, and an empty one for the archive.
struct Fixture {
    _tmp: TempDir,
    input: PathBuf,
    out: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let (input, out) = (tmp.path().join("input"), tmp.path().join("out"));
        let mut random = 1u64;
        let data: Vec<u8> = std::iter::repeat_with(|| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random as u8
        })
        .take(DATA)
        .collect();
        fs::write(&input, data).unwrap();
        fs::create_dir(&out).unwrap();
        Self {
            _tmp: tmp,
            input,
            out,
        }
    }

    fn options(&self, format: ArchiveFormat, volume_size: Option<u64>) -> CreateOptions {
        CreateOptions {
            inputs: vec![self.input.clone()],
            output_path: self.out.join("t.x"),
            format,
            level: CompressionLevel::Fast,
            volume_size,
            threads: 1,
            overwrite: false,
            ..CreateOptions::default()
        }
    }
}

fn create(opts: &CreateOptions) -> Result<OperationSummary, RustyRarError> {
    create_archive(opts, &ProgressTracker::noop("create"), &CancelToken::new())
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[track_caller]
fn assert_taken(result: Result<OperationSummary, RustyRarError>, path: &Path) {
    match result {
        Err(RustyRarError::AlreadyExists(name)) => assert_eq!(name, path.display().to_string()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn free_names_are_used() {
    for format in FORMATS {
        let fx = Fixture::new();
        // Other names do not matter.
        for other in ["t.y", "t.x.0001x", "at.x.001", "t.x.part1"] {
            fs::write(fx.out.join(other), "other").unwrap();
        }
        let single = create(&fx.options(format, None)).unwrap();
        assert_eq!(single.output_path, fx.out.join("t.x"));
        test_archive(
            &single.output_path,
            None,
            &ProgressTracker::noop("x"),
            &CancelToken::new(),
        )
        .unwrap();
        fs::remove_file(&single.output_path).unwrap();
        let split = create(&fx.options(format, SPLIT)).unwrap();
        assert_eq!(
            (split.output_path, split.volume_count),
            (fx.out.join("t.x.001"), 3)
        );
        let made = ["t.x.001", "t.x.002", "t.x.003"];
        let mut expected = [&["t.y", "t.x.0001x", "at.x.001", "t.x.part1"][..], &made].concat();
        expected.sort();
        assert_eq!(names_in(&fx.out), expected, "{format:?}");
        test_archive(
            &fx.out.join(made[0]),
            None,
            &ProgressTracker::noop("x"),
            &CancelToken::new(),
        )
        .unwrap();
        // The same permissions as with `overwrite`.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name| {
                fs::metadata(fx.out.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
            };
            assert_eq!(mode(made[0]), mode("t.y"));
        }
    }
}

#[test]
fn a_taken_name_fails_before_the_work() {
    for (volume_size, name) in [
        (None, "t.x"),
        (SPLIT, "t.x.001"),
        (SPLIT, "t.x.002"),
        // It would look like the end of the new archive.
        (SPLIT, "t.x.007"),
        (SPLIT, "T.X.007"),
        (SPLIT, "t.x.0002"),
    ] {
        for format in FORMATS {
            let fx = Fixture::new();
            let taken = fx.out.join(name);
            fs::write(&taken, "old").unwrap();
            let mut opts = fx.options(format, volume_size);
            // So it must not even look for the input.
            opts.inputs = vec![fx.out.join("missing")];
            assert_taken(create(&opts), &taken);
            assert_eq!(names_in(&fx.out), [name], "{format:?}");
            assert_eq!(fs::read(&taken).unwrap(), b"old");
        }
    }
}

/// Then the names are the same as without the `.001`.
#[test]
fn the_name_of_the_first_volume_can_be_given() {
    let fx = Fixture::new();
    let mut opts = fx.options(ArchiveFormat::SevenZ, SPLIT);
    opts.output_path = fx.out.join("old.7z.001");
    // Not a name of a volume.
    fs::write(fx.out.join("old.7z"), "old").unwrap();
    for name in ["old.7z.001", "old.7z.002", "old.7z.004", "old.7z.120"] {
        let taken = fx.out.join(name);
        fs::write(&taken, "old").unwrap();
        assert_taken(create(&opts), &taken);
        assert_eq!(fs::read(&taken).unwrap(), b"old");
        assert_eq!(names_in(&fx.out), ["old.7z", name]);
        fs::remove_file(&taken).unwrap();
    }
    let made = create(&opts).unwrap();
    assert_eq!(
        (made.output_path, made.volume_count),
        (fx.out.join("old.7z.001"), 3)
    );
    assert_eq!(
        names_in(&fx.out),
        ["old.7z", "old.7z.001", "old.7z.002", "old.7z.003"]
    );
}

#[test]
#[cfg(unix)]
fn folders_and_links_are_in_the_way_too() {
    for (volume_size, name) in [(None, "t.x"), (SPLIT, "t.x.001"), (SPLIT, "t.x.003")] {
        let fx = Fixture::new();
        let taken = fx.out.join(name);
        let opts = fx.options(ArchiveFormat::Zip, volume_size);
        fs::create_dir(&taken).unwrap();
        assert_taken(create(&opts), &taken);
        assert!(taken.is_dir());
        fs::remove_dir(&taken).unwrap();

        std::os::unix::fs::symlink("nowhere", &taken).unwrap();
        assert_taken(create(&opts), &taken);
        assert_eq!(fs::read_link(&taken).unwrap(), Path::new("nowhere"));
        assert_eq!(names_in(&fx.out), [name]);
    }
}

/// Whether `Ä` and `ä` are the same name is up to the disk.
#[test]
#[cfg(target_os = "macos")]
fn the_disk_decides_which_volume_names_are_the_same() {
    for old in ["Ä.7z", "a\u{308}.7z", "A\u{308}.7Z"] {
        for number in ["001", "002", "003", "004", "007", "0002"] {
            let fx = Fixture::new();
            let mut opts = fx.options(ArchiveFormat::SevenZ, SPLIT);
            opts.output_path = fx.out.join("ä.7z");
            let old = format!("{old}.{number}");
            fs::write(fx.out.join(&old), "old").unwrap();
            // In another folder there is no such name.
            fs::write(fx.out.join("Ö.7z.001"), "other").unwrap();
            let before = names_in(&fx.out);
            // Again with an input that is missing: this comes before the work.
            for _ in 0..2 {
                assert_taken(create(&opts), &fx.out.join(format!("ä.7z.{number}")));
                assert_eq!(names_in(&fx.out), before);
                opts.inputs = vec![fx.out.join("missing")];
            }
            assert_eq!(fs::read(fx.out.join(&old)).unwrap(), b"old");
        }
    }
}

#[test]
#[cfg(unix)]
fn a_folder_that_cannot_be_listed_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let mode = |mode| fs::set_permissions(&fx.out, fs::Permissions::from_mode(mode)).unwrap();
    // Files can be made there, but nobody can see which names are taken.
    mode(0o300);
    let result = create(&fx.options(ArchiveFormat::Zip, SPLIT));
    mode(0o700);
    assert!(matches!(result, Err(RustyRarError::Io(_))), "{result:?}");
    assert!(names_in(&fx.out).is_empty());
    // A folder that is not there yet is made.
    let mut opts = fx.options(ArchiveFormat::Zip, SPLIT);
    opts.output_path = fx.out.join("new/t.x");
    create(&opts).unwrap();
}

// ---- With `overwrite: true` ----

/// An older set of volumes, with the content `old N`.
fn write_old(fx: &Fixture, count: usize) -> Vec<(String, Vec<u8>)> {
    for i in 1..=count {
        fs::write(fx.out.join(format!("t.x.{i:03}")), format!("old {i}")).unwrap();
    }
    contents(&fx.out)
}

fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    names_in(dir)
        .into_iter()
        .map(|n| (n.clone(), fs::read(dir.join(n)).unwrap()))
        .collect()
}

#[test]
fn a_new_set_replaces_all_of_the_old_one() {
    for format in FORMATS {
        for old in [0, 1, 2, 3, 6] {
            let fx = Fixture::new();
            write_old(&fx, old);
            let opts = CreateOptions {
                overwrite: true,
                ..fx.options(format, SPLIT)
            };
            let made = create(&opts).unwrap();
            assert_eq!(made.volume_count, 3);
            assert_eq!(
                names_in(&fx.out),
                ["t.x.001", "t.x.002", "t.x.003"],
                "{format:?} {old}"
            );
            let tracker = ProgressTracker::noop("x");
            test_archive(&made.output_path, None, &tracker, &CancelToken::new()).unwrap();
        }
    }
}

/// Such a volume would stay, and then the new archive could not be opened.
#[test]
#[cfg(unix)]
fn an_old_volume_after_a_gap_is_refused() {
    // A name that ends with a slash is a folder, and one with a star is a link that leads nowhere.
    let cases: [(&[&str], &str); 11] = [
        (&["t.x.007/"], "t.x.007"),
        (&["t.x.001", "t.x.002", "t.x.005/"], "t.x.005"),
        (&["t.x.001", "t.x.006*"], "t.x.006"),
        (&["t.x.001", "t.x.002", "t.x.003", "t.x.005"], "t.x.005"),
        (
            &[
                "t.x.001", "t.x.002", "t.x.003", "t.x.004", "t.x.005", "t.x.007",
            ],
            "t.x.007",
        ),
        (&["t.x.005"], "t.x.005"),
        (&["t.x.002"], "t.x.002"),
        (&["t.x.001", "T.X.003"], "T.X.003"),
        (&["t.x.001", "t.x.0002"], "t.x.0002"),
        (&["t.x.001", "t.x.2024"], "t.x.2024"),
        (&["t.x.001", "t.x.002", "Ö.x.004", "t.x.004"], "t.x.004"),
    ];
    for format in FORMATS {
        for (old, named) in cases {
            let fx = Fixture::new();
            for name in old {
                let path = fx.out.join(name.trim_end_matches(['/', '*']));
                if name.ends_with('/') {
                    fs::create_dir(path).unwrap();
                } else if name.ends_with('*') {
                    std::os::unix::fs::symlink("nowhere", path).unwrap();
                } else {
                    fs::write(path, format!("old {name}")).unwrap();
                }
            }
            let state = || {
                let read = |n: String| (fs::read(fx.out.join(&n)).ok(), n);
                names_in(&fx.out).into_iter().map(read).collect::<Vec<_>>()
            };
            let before = state();
            let mut opts = CreateOptions {
                overwrite: true,
                ..fx.options(format, SPLIT)
            };
            // Again with an input that is missing: this comes before the work.
            for _ in 0..2 {
                let result = create(&opts);
                assert!(
                    matches!(&result, Err(RustyRarError::InvalidInput(text))
                        if text.contains(&format!("{named}'")) && text.contains("Move")
                            // There may be no older archive.
                            && !text.contains("old ")),
                    "{format:?} {old:?}: {result:?}"
                );
                assert_eq!(state(), before);
                opts.inputs = vec![fx.out.join("missing")];
            }
        }
    }
}

/// It is the same archive for the disk, so it is replaced and not refused.
#[test]
#[cfg(target_os = "macos")]
fn an_old_set_can_have_another_case() {
    for old in ["T.X", "Ä.x"] {
        let fx = Fixture::new();
        for i in 1..=5 {
            fs::write(fx.out.join(format!("{old}.{i:03}")), "old").unwrap();
        }
        let mut opts = CreateOptions {
            overwrite: true,
            ..fx.options(ArchiveFormat::Zip, SPLIT)
        };
        opts.output_path = fx.out.join(old.to_lowercase());
        let made = create(&opts).unwrap().output_path;
        assert_eq!(names_in(&fx.out).len(), 3);
        test_archive(
            &made,
            None,
            &ProgressTracker::noop("x"),
            &CancelToken::new(),
        )
        .unwrap();
    }
}

#[test]
fn other_files_and_folders_are_no_volumes() {
    let fx = Fixture::new();
    write_old(&fx, 2);
    for name in ["t.y.005", "t.x", "t.x.05", "t.x.000", "Ö.x.005"] {
        fs::write(fx.out.join(name), "other").unwrap();
    }
    // No volume is written like this, and reading ignores folders.
    fs::create_dir(fx.out.join("t.x.0007")).unwrap();
    let opts = CreateOptions {
        overwrite: true,
        ..fx.options(ArchiveFormat::Zip, SPLIT)
    };
    let made = create(&opts).unwrap();
    assert!(made.skipped.is_empty(), "{:?}", made.skipped);
    test_archive(
        &made.output_path,
        None,
        &ProgressTracker::noop("x"),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(names_in(&fx.out).len(), 3 + 6);
}

#[test]
fn a_volume_after_a_gap_that_appears_during_the_work_is_refused() {
    let fx = Fixture::new();
    let mut before = write_old(&fx, 2);
    File::options()
        .write(true)
        .open(&fx.input)
        .unwrap()
        .set_len(17 << 20)
        .unwrap();
    let mut opts = fx.options(ArchiveFormat::Zip, LARGE_SPLIT);
    opts.overwrite = true;
    let late = fx.out.join("t.x.009");
    let tracker = act_mid_work(move || fs::write(&late, "late").unwrap());
    let result = create_archive(&opts, &tracker, &CancelToken::new());
    assert!(
        matches!(&result, Err(RustyRarError::InvalidInput(text)) if text.contains("t.x.009")),
        "{result:?}"
    );
    before.push(("t.x.009".into(), b"late".to_vec()));
    assert_eq!(contents(&fx.out), before);
}

#[test]
fn an_old_set_survives_a_cancel_and_an_error() {
    for format in FORMATS {
        for cancelled in [true, false] {
            let fx = Fixture::new();
            let old = write_old(&fx, 5);
            File::options()
                .write(true)
                .open(&fx.input)
                .unwrap()
                .set_len(17 << 20)
                .unwrap();
            let mut opts = fx.options(format, LARGE_SPLIT);
            opts.overwrite = true;
            let cancel = CancelToken::new();
            let (token, input) = (cancel.clone(), fx.input.clone());
            let tracker = act_mid_work(move || {
                if cancelled {
                    token.cancel();
                } else {
                    File::options()
                        .write(true)
                        .open(&input)
                        .unwrap()
                        .set_len(10)
                        .unwrap();
                }
            });
            let result = create_archive(&opts, &tracker, &cancel);
            assert!(result.is_err(), "{format:?}: {result:?}");
            assert_eq!(matches!(result, Err(RustyRarError::Cancelled)), cancelled);
            assert!(
                contents(&fx.out) == old,
                "{format:?}: {:?}",
                names_in(&fx.out)
            );
        }
    }
}

/// The old volumes are still there while the new ones are made.
#[test]
fn an_old_set_is_not_packed_into_the_new_one() {
    let fx = Fixture::new();
    for format in [
        ArchiveFormat::Zip,
        ArchiveFormat::SevenZ,
        ArchiveFormat::Tar,
    ] {
        let opts = CreateOptions {
            inputs: vec![fx.out.clone()],
            overwrite: true,
            ..fx.options(format, SPLIT)
        };
        fs::copy(&fx.input, fx.out.join("data")).unwrap();
        let first = create(&opts).unwrap();
        let second = create(&opts).unwrap();
        assert_eq!(
            (first.files_processed, second.files_processed),
            (1, 1),
            "{format:?}"
        );
    }
}

#[test]
fn a_folder_with_the_name_of_a_volume_fails_before_the_work() {
    let fx = Fixture::new();
    write_old(&fx, 1);
    fs::create_dir(fx.out.join("t.x.002")).unwrap();
    let mut opts = fx.options(ArchiveFormat::Zip, SPLIT);
    opts.overwrite = true;
    let result = create(&opts);
    assert!(
        matches!(result, Err(RustyRarError::InvalidInput(_))),
        "{result:?}"
    );
    assert_eq!(names_in(&fx.out), ["t.x.001", "t.x.002"]);
}

/// A tracker that calls `act` once, while the input is being read. Progress is throttled,
/// hence the sleeps.
fn act_mid_work(act: impl Fn() + Send + Sync + 'static) -> ProgressTracker {
    let done = AtomicBool::new(false);
    let tracker = ProgressTracker::new("create", 0, 0, move |event| {
        if event.bytes_done == 0 {
            std::thread::sleep(GAP);
        } else if !done.swap(true, Ordering::SeqCst) {
            act();
        }
    });
    std::thread::sleep(GAP);
    tracker
}

/// `volume_size` with which `large` gives several volumes.
const LARGE_SPLIT: Option<u64> = Some(6 << 20);

#[test]
fn a_name_that_is_taken_during_the_work_stays() {
    for format in FORMATS {
        for (volume_size, name) in [
            (None, "t.x"),
            (LARGE_SPLIT, "t.x.001"),
            (LARGE_SPLIT, "t.x.002"),
            (LARGE_SPLIT, "t.x.099"),
        ] {
            let fx = Fixture::new();
            let mut opts = fx.options(format, volume_size);
            opts.level = CompressionLevel::Store;
            // The larger file is read while the archive is written.
            File::options()
                .write(true)
                .open(&fx.input)
                .unwrap()
                .set_len(17 << 20)
                .unwrap();
            let taken = fx.out.join(name);
            let path = taken.clone();
            let tracker = act_mid_work(move || fs::write(&path, "new").unwrap());
            assert_taken(create_archive(&opts, &tracker, &CancelToken::new()), &taken);
            assert_eq!(names_in(&fx.out), [name], "{format:?}");
            assert_eq!(fs::read(&taken).unwrap(), b"new", "{format:?}");
        }
    }
}

#[test]
fn a_cancelled_creation_leaves_nothing() {
    for volume_size in [None, LARGE_SPLIT] {
        let fx = Fixture::new();
        File::options()
            .write(true)
            .open(&fx.input)
            .unwrap()
            .set_len(17 << 20)
            .unwrap();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let tracker = act_mid_work(move || token.cancel());
        let result = create_archive(
            &fx.options(ArchiveFormat::Tar, volume_size),
            &tracker,
            &cancel,
        );
        assert!(
            matches!(result, Err(RustyRarError::Cancelled)),
            "{result:?}"
        );
        assert!(names_in(&fx.out).is_empty());
    }
}

/// Create the same archive several times at once. Only one can get the names.
fn race(fx: &Fixture, volume_size: Option<u64>) {
    const JOBS: usize = 4;
    let barrier = Barrier::new(JOBS);
    let results: Vec<_> = std::thread::scope(|scope| {
        let job = || {
            barrier.wait();
            create(&fx.options(ArchiveFormat::Tar, volume_size))
        };
        let jobs: Vec<_> = (0..JOBS).map(|_| scope.spawn(job)).collect();
        jobs.into_iter().map(|job| job.join().unwrap()).collect()
    });
    let (made, failed): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    assert_eq!(made.len(), 1, "{failed:?}");
    for result in failed {
        assert!(
            matches!(result, Err(RustyRarError::AlreadyExists(_))),
            "{result:?}"
        );
    }
    let made = made.into_iter().next().unwrap().unwrap();
    assert_eq!(names_in(&fx.out).len(), made.volume_count);
    test_archive(
        &made.output_path,
        None,
        &ProgressTracker::noop("x"),
        &CancelToken::new(),
    )
    .unwrap();
}

#[test]
fn only_one_of_several_creations_gets_the_name() {
    for _ in 0..25 {
        race(&Fixture::new(), None);
        race(&Fixture::new(), SPLIT);
    }
}

/// These cannot rename without replacing.
#[test]
#[cfg(target_os = "macos")]
fn it_also_works_on_exfat_and_fat32() {
    for disk in disk::disks() {
        for (volume_size, name) in [(None, "t.x"), (SPLIT, "t.x.002")] {
            let mut fx = Fixture::new();
            fx.out = disk.mount.join(name);
            fs::create_dir(&fx.out).unwrap();
            race(&fx, volume_size);
            let before = names_in(&fx.out);
            let mut opts = fx.options(ArchiveFormat::Zip, volume_size);
            let result = create(&opts);
            assert!(
                matches!(result, Err(RustyRarError::AlreadyExists(_))),
                "{result:?}"
            );
            assert_eq!(names_in(&fx.out), before);
            opts.overwrite = true;
            let made = create(&opts).unwrap().output_path;
            assert_eq!(names_in(&fx.out), before);
            test_archive(
                &made,
                None,
                &ProgressTracker::noop("x"),
                &CancelToken::new(),
            )
            .unwrap();
        }
    }
}
