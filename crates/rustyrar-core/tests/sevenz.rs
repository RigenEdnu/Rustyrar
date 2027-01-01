//! 7Z archives of 7-Zip and of older versions, and what 7-Zip makes of ours.
#![cfg(unix)]

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    OperationSummary, ProgressTracker, RustyRarError, create_archive, extract_archive, list_archive,
    preview_entry, test_archive,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const LEVELS: [CompressionLevel; 4] = [
    CompressionLevel::Store,
    CompressionLevel::Fast,
    CompressionLevel::Normal,
    CompressionLevel::Maximum,
];

struct Fixture {
    tmp: TempDir,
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

    fn out(&self) -> PathBuf {
        self.path("out")
    }

    fn write(&self, name: &str, data: &[u8]) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), data).unwrap();
    }

    /// Options to pack the folder `src` into `t.7z`.
    fn options(&self, level: CompressionLevel) -> CreateOptions {
        CreateOptions {
            inputs: vec![self.path("src")],
            output_path: self.path("t.7z"),
            format: ArchiveFormat::SevenZ,
            level,
            password: None,
            threads: 0,
            volume_size: None,
            overwrite: true,
        }
    }

    fn extract(
        &self,
        archive: &Path,
        password: Option<&str>,
        selected: &[&str],
    ) -> Result<OperationSummary, RustyRarError> {
        let opts = ExtractOptions {
            archive_path: archive.to_path_buf(),
            target: ExtractTarget::Custom(self.out()),
            password: password.map(str::to_owned),
            selected_entries: selected.iter().map(|s| s.to_string()).collect(),
            overwrite: true,
            name_encoding: Default::default(),
        };
        extract_archive(
            &opts,
            0,
            &ProgressTracker::noop("extract"),
            &CancelToken::new(),
        )
    }
}

fn create(opts: &CreateOptions) -> PathBuf {
    let tracker = ProgressTracker::noop("create");
    create_archive(opts, &tracker, &CancelToken::new())
        .unwrap()
        .output_path
}

fn with_password(opts: CreateOptions, password: Option<&str>) -> CreateOptions {
    CreateOptions {
        password: password.map(str::to_owned),
        ..opts
    }
}

fn have_7z() -> bool {
    let found = Command::new("7z").output().is_ok();
    if !found {
        println!("note: 7z is not installed, so a part of this test did nothing");
    }
    found
}

fn run_7z(dir: &Path, args: &[&str]) {
    let out = Command::new("7z")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

/// Bytes that no format can make smaller.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64 ^ seed;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

/// The start of an ELF program for x86-64, and some data.
fn x86_program() -> Vec<u8> {
    let mut program = b"\x7fELF\x02\x01".to_vec();
    program.resize(18, 0);
    program.extend([62, 0]);
    program.extend(noise(20_000, 5));
    // Calls, which the filter changes.
    for i in 0..2000u32 {
        program.extend([0xe8]);
        program.extend((100_000 - i * 5).to_le_bytes());
    }
    program
}

#[test]
fn seven_zip_accepts_every_level() {
    if !have_7z() {
        return;
    }
    for level in LEVELS {
        for password in [None, Some("pw")] {
            let fx = Fixture::new();
            fx.write("src/a.txt", &b"some text ".repeat(5000));
            fx.write("src/b.bin", &noise(50_000, 2));
            fx.write("src/program", &x86_program());
            fx.write("src/none", b"");
            fs::create_dir(fx.path("src/empty")).unwrap();
            create(&with_password(fx.options(level), password));
            run_7z(fx.tmp.path(), &["t", "-ppw", "t.7z"]);
            run_7z(fx.tmp.path(), &["x", "-ppw", "-oout", "t.7z"]);
            for name in ["a.txt", "b.bin", "program", "none"] {
                let read = |dir| fs::read(fx.path(dir).join(name)).unwrap();
                assert!(
                    read("src") == read("out/src"),
                    "{level:?} {password:?} {name}"
                );
            }
        }
    }
}

#[test]
fn archives_of_seven_zip_can_be_read() {
    if !have_7z() {
        return;
    }
    let fx = Fixture::new();
    fx.write("src/a.txt", &b"some text ".repeat(5000));
    fx.write("src/b.bin", &x86_program());
    let split = [
        "-m0=BCJ2", "-m1=LZMA", "-m2=LZMA", "-m3=LZMA", "-mb0:1", "-mb0s1:2", "-mb0s2:3",
    ];
    let cases: [(&str, &[&str]); 14] = [
        ("lzma", &["-m0=LZMA"]),
        ("lzma2", &["-m0=LZMA2"]),
        ("bcj", &["-m0=BCJ", "-m1=LZMA"]),
        ("bcj2", &split),
        ("ppmd", &["-m0=PPMd"]),
        ("bzip2", &["-m0=BZip2"]),
        ("deflate", &["-m0=Deflate"]),
        ("copy", &["-mx=0"]),
        ("delta", &["-m0=Delta:4", "-m1=LZMA2"]),
        ("best", &["-mx=9"]),
        ("single", &["-ms=off"]),
        ("password", &["-ppw"]),
        ("names", &["-ppw", "-mhe=on"]),
        ("names-ppmd", &["-ppw", "-mhe=on", "-m0=PPMd"]),
    ];
    for (name, options) in cases {
        let file = format!("{name}.7z");
        run_7z(
            fx.tmp.path(),
            &[&["a"], options, &[file.as_str(), "src"]].concat(),
        );
        let archive = fx.path(&file);
        let password = options.contains(&"-ppw").then_some("pw");
        let listing = list_archive(&archive, password).unwrap();
        assert_eq!(listing.entry_count, 2, "{name}");
        println!(
            "{name}: {:?}",
            listing
                .entries
                .iter()
                .map(|e| &e.method)
                .collect::<Vec<_>>()
        );
        fx.extract(&archive, password, &[])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        for file in ["src/a.txt", "src/b.bin"] {
            let same = fs::read(fx.out().join(file)).unwrap() == fs::read(fx.path(file)).unwrap();
            assert!(same, "{name}: {file}");
        }
        fs::remove_dir_all(fx.out()).unwrap();
        let tracker = ProgressTracker::noop("test");
        test_archive(&archive, password, &tracker, &CancelToken::new()).unwrap();
        preview_entry(&archive, "src/a.txt", password).unwrap();
    }
}

#[test]
fn archives_of_older_versions_can_be_read() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    for (name, password) in [
        ("made-by-0.3.1.7z", None),
        ("made-by-0.3.1-password.7z", Some("secret")),
    ] {
        let fx = Fixture::new();
        fx.extract(&data.join(name), password, &[]).unwrap();
        let read = |name: &str| fs::read_to_string(fx.out().join(name)).unwrap();
        assert_eq!(read("old/a.txt"), "hello from the old version\n");
        assert!(read("old/sub/b.txt").ends_with("line 200 of a longer text\n"));
        assert_eq!(read("old/none"), "");
        assert!(fx.out().join("old/empty").is_dir());
        let listing = list_archive(&data.join(name), password).unwrap();
        assert!(
            listing
                .entries
                .iter()
                .any(|e| e.path == "old/empty" && e.is_dir)
        );
    }
}
