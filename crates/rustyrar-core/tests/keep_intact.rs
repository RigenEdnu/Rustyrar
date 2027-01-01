//! Archives keep the whole content of files, and what cannot be packed is an error or reported.
#![cfg(unix)]

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    MIN_EVENT_GAP, OperationSummary, ProgressTracker, RustyRarError, create_archive, extract_archive,
    list_archive,
};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

/// Longer than the time without progress events that every tracker keeps between two of them.
const GAP: Duration = MIN_EVENT_GAP.saturating_mul(2);

/// 2020-01-01 00:00:00 UTC.
const DATE: i64 = 1_577_836_800;

struct Fixture {
    tmp: TempDir,
}

impl Drop for Fixture {
    /// Read-only folders would stop the temporary folder from being deleted.
    fn drop(&mut self) {
        for entry in walkdir::WalkDir::new(self.tmp.path()).into_iter().flatten() {
            if entry.file_type().is_dir() {
                let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o755));
            }
        }
    }
}

impl Fixture {
    fn new() -> Self {
        Self {
            tmp: TempDir::new().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    /// Pack `inputs` with RustyRAR into the file `name`.
    fn pack_own(
        &self,
        name: &str,
        format: ArchiveFormat,
        inputs: &[PathBuf],
        password: Option<&str>,
    ) -> Result<PathBuf, RustyRarError> {
        let archive = self.path(name);
        let tracker = ProgressTracker::noop("create");
        let opts = create_opts(&archive, format, inputs, password);
        create_archive(&opts, &tracker, &CancelToken::new())?;
        Ok(archive)
    }

    fn write(&self, name: &str, data: &[u8]) -> PathBuf {
        fs::write(self.path(name), data).unwrap();
        self.path(name)
    }

    fn out(&self) -> PathBuf {
        self.path("out")
    }

    fn extract(&self, archive: &Path) -> Result<OperationSummary, RustyRarError> {
        let opts = ExtractOptions {
            archive_path: archive.to_path_buf(),
            target: ExtractTarget::Custom(self.out()),
            password: None,
            selected_entries: Vec::new(),
            overwrite: true,
            name_encoding: Default::default(),
        };
        let tracker = ProgressTracker::noop("extract");
        extract_archive(&opts, 4, &tracker, &CancelToken::new())
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.out().join(name)).unwrap()
    }

}

fn create_opts(
    output: &Path,
    format: ArchiveFormat,
    inputs: &[PathBuf],
    password: Option<&str>,
) -> CreateOptions {
    CreateOptions {
        inputs: inputs.to_vec(),
        output_path: output.to_path_buf(),
        format,
        level: CompressionLevel::Fast,
        password: password.map(str::to_owned),
        threads: 2,
        volume_size: None,
        overwrite: true,
    }
}

/// The formats for several files and folders.
const DETAIL_FORMATS: [ArchiveFormat; 5] = [
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
];

fn set_date(path: &Path, date: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(date)
        .unwrap();
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|dir| {
            dir.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_single_stream_follows_a_linked_input() {
    for format in [ArchiveFormat::Gz, ArchiveFormat::Zst] {
        let fx = Fixture::new();
        fx.write("real", b"content");
        symlink("real", fx.path("a")).unwrap();
        let name = format!("a.{}", format.extension());
        let archive = fx.pack_own(&name, format, &[fx.path("a")], None).unwrap();
        fx.extract(&archive).unwrap();
        assert_eq!(fx.read("a"), "content", "{format:?}");
    }
}

#[test]
fn unreadable_input_names_the_file_and_keeps_the_old_archive() {
    // Larger ZIP inputs are read while the archive is written, smaller ones before.
    let large = 17 * 1024 * 1024;
    for (format, len) in DETAIL_FORMATS
        .into_iter()
        .chain([ArchiveFormat::Gz, ArchiveFormat::Zst])
        .map(|format| (format, 3))
        .chain([(ArchiveFormat::Zip, large)])
    {
        let fx = Fixture::new();
        fs::create_dir(fx.path("src")).unwrap();
        fx.write("src/a.txt", b"fine");
        let locked = fx.path("src/locked.bin");
        File::create(&locked).unwrap().set_len(len).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        fs::create_dir(fx.path("dest")).unwrap();
        let output = fx.write("dest/old", b"old");
        let input = match format {
            ArchiveFormat::Gz | ArchiveFormat::Zst => locked.clone(),
            _ => fx.path("src"),
        };

        let res = fx.pack_own("dest/old", format, &[input], None);
        let message = res.expect_err(&format!("{format:?}")).to_string();
        assert!(message.contains("locked.bin"), "{format:?}: {message}");
        assert_eq!(fs::read(output).unwrap(), b"old", "{format:?}");
        assert_eq!(names_in(&fx.path("dest")), ["old"], "{format:?}");
    }
}

/// Every format that RustyRAR creates.
const CREATE_FORMATS: [ArchiveFormat; 7] = [
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
    ArchiveFormat::Gz,
    ArchiveFormat::Zst,
];

/// Larger ZIP inputs are read while the archive is written, smaller ones before.
const LARGE: u64 = 17 * 1024 * 1024;

/// A file that is large enough to be changed while it is read.
fn first_len(format: ArchiveFormat) -> u64 {
    if format == ArchiveFormat::Zip {
        LARGE
    } else {
        8 * 1024 * 1024
    }
}

struct Created {
    fx: Fixture,
    output: PathBuf,
    result: Result<OperationSummary, RustyRarError>,
}

impl Created {
    /// The job failed, and left the old archive and no other file behind.
    fn failure(&self) -> String {
        let message = self
            .result
            .as_ref()
            .expect_err("success was reported")
            .to_string();
        assert_eq!(fs::read(&self.output).unwrap(), b"old");
        assert_eq!(names_in(&self.fx.path("dest")).len(), 1);
        message
    }
}

/// Create an archive of `a.bin`, and of `b.bin` if `b_len` is given, and call `act` while the
/// first of them is being read.
fn create_while(
    format: ArchiveFormat,
    b_len: Option<u64>,
    act: impl Fn(&Path, &Path) + Send + Sync + 'static,
) -> Created {
    let fx = Fixture::new();
    let a = fx.path("a.bin");
    File::create(&a)
        .unwrap()
        .set_len(first_len(format))
        .unwrap();
    set_date(
        &a,
        SystemTime::UNIX_EPOCH + Duration::from_secs(DATE as u64),
    );
    let b = fx.path("b.bin");
    let mut inputs = vec![a.clone()];
    if let Some(len) = b_len {
        File::create(&b).unwrap().set_len(len).unwrap();
        inputs.push(b.clone());
    }
    fs::create_dir(fx.path("dest")).unwrap();
    let output = fx.write(&format!("dest/a.bin.{}", format.extension()), b"old");
    let (tracker, at) = act_mid_entry(move || act(&a, &b));
    let mut opts = create_opts(&output, format, &inputs, None);
    if format == ArchiveFormat::SevenZ {
        // With more, both files would be read at the same time.
        opts.threads = 1;
    }
    let result = create_archive(&opts, &tracker, &CancelToken::new());
    assert!(
        at.load(Ordering::SeqCst) > 0,
        "{format:?}: nothing was done to the files"
    );
    Created { fx, output, result }
}

#[test]
fn a_file_that_disappears_is_named() {
    for format in DETAIL_FORMATS {
        // Large enough that ZIP has not read it in advance.
        let job = create_while(format, Some(LARGE), |_, b| fs::remove_file(b).unwrap());
        let message = job.failure();
        assert!(message.contains("b.bin"), "{format:?}: {message}");
    }
}

#[test]
fn a_file_that_shrinks_while_it_is_read_is_named() {
    for format in CREATE_FORMATS {
        let job = create_while(format, None, |a, _| {
            File::options()
                .write(true)
                .open(a)
                .unwrap()
                .set_len(10)
                .unwrap();
        });
        let message = job.failure();
        assert!(message.contains("a.bin"), "{format:?}: {message}");
        assert!(message.contains("shorter"), "{format:?}: {message}");
    }
}

#[test]
fn a_file_that_changes_while_it_is_read_is_reported() {
    let grow = |a: &Path| {
        let mut file = File::options().append(true).open(a).unwrap();
        file.write_all(b"more").unwrap();
    };
    let touch = |a: &Path| set_date(a, SystemTime::now());
    for format in CREATE_FORMATS {
        for (act, what) in [
            (grow as fn(&Path), "grown"),
            (touch as fn(&Path), "touched"),
        ] {
            let job = create_while(format, None, move |a, _| act(a));
            let summary = job.result.as_ref().unwrap();
            let reported: Vec<_> = summary
                .skipped
                .iter()
                .map(|s| (s.path.as_str(), s.reason.as_str()))
                .collect();
            let expected = [("a.bin", "changed while it was being read")];
            assert_eq!(reported, expected, "{format:?} {what}");
            job.fx.extract(&job.output).unwrap();
            let len = fs::metadata(job.fx.out().join("a.bin")).unwrap().len();
            assert_eq!(len, first_len(format), "{format:?} {what}");
        }
    }
}

fn make_pipe(path: &Path) {
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
}

/// Fails instead of hanging for ever if a pipe is read.
fn create_in_time(opts: CreateOptions) -> Result<OperationSummary, RustyRarError> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tracker = ProgressTracker::noop("create");
        send.send(create_archive(&opts, &tracker, &CancelToken::new()))
            .ok();
    });
    receive
        .recv_timeout(Duration::from_secs(20))
        .expect("creation hangs")
}

fn reports(summary: &OperationSummary) -> Vec<(&str, &str)> {
    let mut all: Vec<_> = summary
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason.as_str()))
        .collect();
    all.sort();
    all
}

fn listed(archive: &Path) -> Vec<String> {
    let listing = list_archive(archive, None).unwrap();
    let mut names: Vec<_> = listing
        .entries
        .iter()
        .map(|e| e.path.trim_end_matches('/').to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn pipes_sockets_and_devices_are_left_out_and_reported() {
    for format in CREATE_FORMATS {
        if matches!(format, ArchiveFormat::Gz | ArchiveFormat::Zst) {
            continue;
        }
        let fx = Fixture::new();
        fs::create_dir(fx.path("src")).unwrap();
        fx.write("src/a", b"a");
        make_pipe(&fx.path("src/pipe"));
        let _socket = std::os::unix::net::UnixListener::bind(fx.path("src/socket")).unwrap();
        let output = fx.path(&format!("t.{}", format.extension()));
        let inputs = [fx.path("src"), PathBuf::from("/dev/null")];
        let summary = create_in_time(create_opts(&output, format, &inputs, None)).unwrap();
        let expected = ["null", "src/pipe", "src/socket"].map(|name| (name, "not a regular file"));
        assert_eq!(reports(&summary), expected, "{format:?}");
        assert_eq!(listed(&output), ["src", "src/a"], "{format:?}");
    }
}

#[test]
fn a_pipe_as_the_only_input_is_an_error() {
    for format in CREATE_FORMATS {
        let fx = Fixture::new();
        make_pipe(&fx.path("pipe"));
        let output = fx.path("t");
        let opts = create_opts(&output, format, &[fx.path("pipe")], None);
        let message = create_in_time(opts)
            .expect_err(&format!("{format:?}"))
            .to_string();
        assert!(
            message.contains("pipe' is not a regular file"),
            "{format:?}: {message}"
        );
        assert!(!output.exists(), "{format:?}");
    }
}

#[test]
fn an_archive_of_nothing_is_an_error() {
    for format in CREATE_FORMATS {
        let fx = Fixture::new();
        make_pipe(&fx.path("one"));
        make_pipe(&fx.path("two"));
        let output = fx.write("t", b"old");
        let opts = create_opts(&output, format, &[fx.path("one"), fx.path("two")], None);
        let res = create_in_time(opts);
        assert!(
            matches!(res, Err(RustyRarError::InvalidInput(_))),
            "{format:?}: {res:?}"
        );
        if !matches!(format, ArchiveFormat::Gz | ArchiveFormat::Zst) {
            let message = res.unwrap_err().to_string();
            assert!(
                message.contains("nothing to store: 'one'"),
                "{format:?}: {message}"
            );
        }
        assert_eq!(fs::read(&output).unwrap(), b"old", "{format:?}");
    }
}

#[test]
fn a_file_swapped_for_a_pipe_is_named() {
    for format in DETAIL_FORMATS {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let job = create_while(format, Some(LARGE), |_, b| {
                fs::remove_file(b).unwrap();
                make_pipe(b);
            });
            send.send(job).ok();
        });
        let job = receive
            .recv_timeout(Duration::from_secs(60))
            .expect("creation hangs");
        let message = job.failure();
        assert!(
            message.contains("b.bin' is not a regular file"),
            "{format:?}: {message}"
        );
    }
}

#[test]
fn inputs_with_one_name_are_an_error() {
    for format in CREATE_FORMATS {
        if matches!(format, ArchiveFormat::Gz | ArchiveFormat::Zst) {
            continue;
        }
        let fx = Fixture::new();
        for dir in ["p/d", "q/d"] {
            fs::create_dir_all(fx.path(dir)).unwrap();
        }
        fx.write("p/n.txt", b"first");
        fx.write("q/n.txt", b"second");
        let output = fx.path(&format!("t.{}", format.extension()));
        for dir in ["q/x", "p/e", "q/e"] {
            fs::create_dir(fx.path(dir)).unwrap();
        }
        fx.write("p/x", b"a file");
        fx.write("q/x/n.txt", b"in a folder");
        // Also two files that are in folders with one name.
        fx.write("p/e/n.txt", b"first");
        fx.write("q/e/n.txt", b"second");
        for (first, second) in [
            ("p/n.txt", "q/n.txt"),
            ("p/x", "q/x"),
            ("q/x", "p/x"),
            ("p/e", "q/e"),
        ] {
            let inputs = [fx.path(first), fx.path(second)];
            let res = fx.pack_own("t", format, &inputs, None);
            let message = res.expect_err(&format!("{format:?}")).to_string();
            for input in inputs {
                assert!(
                    message.contains(input.to_str().unwrap()),
                    "{format:?}: {message}"
                );
            }
            assert!(!fx.path("t").exists(), "{format:?}");
        }
        // The same file twice is one entry.
        let inputs = [
            fx.path("p/n.txt"),
            fx.path("q/../p/n.txt"),
            fx.path("p/./n.txt"),
        ];
        let archive = fx
            .pack_own(output.to_str().unwrap(), format, &inputs, None)
            .unwrap();
        assert_eq!(listed(&archive), ["n.txt"], "{format:?}");
    }
}

/// Two folders with one name become one in the archive, at each level.
#[test]
fn folders_with_one_name_are_joined() {
    for format in CREATE_FORMATS {
        if matches!(format, ArchiveFormat::Gz | ArchiveFormat::Zst) {
            continue;
        }
        let fx = Fixture::new();
        for dir in ["p/docs/sub", "q/docs/sub"] {
            fs::create_dir_all(fx.path(dir)).unwrap();
        }
        fx.write("p/docs/a.txt", b"first");
        fx.write("p/docs/sub/c.txt", b"third");
        fx.write("q/docs/b.txt", b"second");
        fx.write("q/docs/sub/d.txt", b"fourth");
        let inputs = [fx.path("p/docs"), fx.path("q/docs")];
        let archive = fx.pack_own("t", format, &inputs, None).unwrap();
        let expected = [
            "docs",
            "docs/a.txt",
            "docs/b.txt",
            "docs/sub",
            "docs/sub/c.txt",
            "docs/sub/d.txt",
        ];
        assert_eq!(listed(&archive), expected, "{format:?}");
    }
}

/// Also if the new name of a folder is that of another one.
#[cfg(unix)]
#[test]
fn a_folder_that_is_joined_under_a_new_name_is_reported() {
    let fx = Fixture::new();
    for (dir, file) in [("p/a_b", "1.txt"), ("q/a\\b", "2.txt")] {
        fs::create_dir_all(fx.path(dir)).unwrap();
        fx.write(&format!("{dir}/{file}"), b"data");
    }
    let output = fx.path("t.zip");
    let inputs = [fx.path("p/a_b"), fx.path("q/a\\b")];
    let opts = create_opts(&output, ArchiveFormat::Zip, &inputs, None);
    let tracker = ProgressTracker::noop("create");
    let summary = create_archive(&opts, &tracker, &CancelToken::new()).unwrap();
    assert_eq!(reports(&summary), [("a\\b", "stored as \"a_b\"")]);
    assert_eq!(listed(&output), ["a_b", "a_b/1.txt", "a_b/2.txt"]);
}

#[test]
fn a_backslash_in_a_name_is_replaced_and_reported() {
    for format in CREATE_FORMATS {
        if matches!(format, ArchiveFormat::Gz | ArchiveFormat::Zst) {
            continue;
        }
        let fx = Fixture::new();
        fs::create_dir_all(fx.path("c/a")).unwrap();
        fx.write("c/a\\b", b"one");
        fx.write("c/a/b", b"two");
        fx.write("x\\y", b"three");
        let output = fx.path(&format!("t.{}", format.extension()));
        let inputs = [fx.path("c"), fx.path("x\\y")];
        let tracker = ProgressTracker::noop("create");
        let opts = create_opts(&output, format, &inputs, None);
        let summary = create_archive(&opts, &tracker, &CancelToken::new()).unwrap();
        let expected = [
            ("c/a\\b", "stored as \"c/a_b\""),
            ("x\\y", "stored as \"x_y\""),
        ];
        assert_eq!(reports(&summary), expected, "{format:?}");
        assert_eq!(
            listed(&output),
            ["c", "c/a", "c/a/b", "c/a_b", "x_y"],
            "{format:?}"
        );

        // The new name is taken.
        fx.write("c/a_b", b"four");
        let res = fx.pack_own("u", format, &[fx.path("c")], None);
        let message = res.expect_err(&format!("{format:?}")).to_string();
        assert!(
            message.contains("c/a\\b") && message.contains("c/a_b"),
            "{message}"
        );
        assert!(!fx.path("u").exists(), "{format:?}");
    }
}

#[test]
fn a_missing_gz_input_is_named() {
    let fx = Fixture::new();
    for format in [ArchiveFormat::Gz, ArchiveFormat::Zst] {
        let res = fx.pack_own("t", format, &[fx.path("absent.txt")], None);
        let message = res.expect_err("missing").to_string();
        assert!(message.contains("absent.txt"), "{format:?}: {message}");
        assert!(message.contains("No such file"), "{format:?}: {message}");
    }
}

/// A tracker that calls `act` once, when the first bytes of an entry are done, and stores how many
/// those were. Progress is throttled, hence the sleeps.
fn act_mid_entry(act: impl Fn() + Send + Sync + 'static) -> (ProgressTracker, Arc<AtomicU64>) {
    let at = Arc::new(AtomicU64::new(0));
    let seen = at.clone();
    let tracker = ProgressTracker::new("test", 0, 0, move |ev| {
        if ev.bytes_done == 0 {
            std::thread::sleep(GAP);
        } else if ev.files_done == 0 && seen.load(Ordering::SeqCst) == 0 {
            seen.store(ev.bytes_done, Ordering::SeqCst);
            act();
        }
    });
    std::thread::sleep(GAP);
    (tracker, at)
}
