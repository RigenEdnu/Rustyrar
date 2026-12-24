#![cfg(unix)]

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    OperationSummary, ProgressTracker, RustyRarError, create_archive, extract_archive,
};
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const FORMATS: [ArchiveFormat; 3] = [
    ArchiveFormat::TarGz,
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
];

fn create(
    inputs: Vec<PathBuf>,
    out: &Path,
    format: ArchiveFormat,
    password: Option<&str>,
) -> Result<OperationSummary, RustyRarError> {
    let opts = CreateOptions {
        inputs,
        output_path: out.to_path_buf(),
        format,
        level: CompressionLevel::Fast,
        password: password.map(str::to_owned),
        threads: 1,
    };
    create_archive(&opts, &ProgressTracker::noop("create"), &CancelToken::new())
}

fn extract(
    archive: &Path,
    dest: &Path,
    password: Option<&str>,
) -> Result<OperationSummary, RustyRarError> {
    let opts = ExtractOptions {
        archive_path: archive.to_path_buf(),
        target: ExtractTarget::Custom(dest.to_path_buf()),
        password: password.map(str::to_owned),
        selected_entries: vec![],
        overwrite: true,
    };
    extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new())
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[test]
fn executable_bit_survives_roundtrip() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("run.sh"), "#!/bin/sh\n").unwrap();
        fs::write(src.join("data.txt"), "x").unwrap();
        fs::set_permissions(src.join("run.sh"), Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(src.join("data.txt"), Permissions::from_mode(0o644)).unwrap();
        let archive = tmp.path().join(format!("a.{}", format.extension()));
        create(vec![src], &archive, format, None).unwrap();

        // File lama dengan mode lain tidak boleh menentukan mode baru.
        let out = tmp.path().join("out");
        fs::create_dir_all(out.join("pkg")).unwrap();
        fs::write(out.join("pkg/run.sh"), "old").unwrap();
        fs::set_permissions(out.join("pkg/run.sh"), Permissions::from_mode(0o600)).unwrap();
        extract(&archive, &out, None).unwrap();
        assert_ne!(mode(&out.join("pkg/run.sh")) & 0o100, 0, "{format:?}");
        assert_eq!(mode(&out.join("pkg/data.txt")) & 0o111, 0, "{format:?}");
    }
}

#[test]
fn setuid_is_stripped() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("setuid.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let data = b"#!/bin/sh\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o6755);
        header.set_cksum();
        builder.append_data(&mut header, "tool", &data[..]).unwrap();
        builder.finish().unwrap();
    }

    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    let m = mode(&out.join("tool"));
    assert_eq!(m & 0o7000, 0);
    assert_ne!(m & 0o100, 0);
}

#[test]
fn zero_mode_uses_system_default() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("zero.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let data = b"hello\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0);
        header.set_cksum();
        builder.append_data(&mut header, "plain.txt", &data[..]).unwrap();
        builder.finish().unwrap();
    }

    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    let m = mode(&out.join("plain.txt"));
    assert_eq!(m & 0o600, 0o600);
}
