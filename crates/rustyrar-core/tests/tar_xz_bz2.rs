use bzip2::Compression;
use bzip2::write::BzEncoder;
use lzma_rust2::{XzOptions, XzWriter};
use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    PreviewContent, ProgressTracker, RustyRarError, archive_folder_stem, create_archive,
    extract_archive, list_archive, preview_entry, test_archive,
};
use std::fs;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

fn build_tar_bytes() -> Vec<u8> {
    let mut tar_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_buf);
        let data = b"hello tar.xz and tar.bz2\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "pkg/hello.txt", &data[..]).unwrap();
        builder.finish().unwrap();
    }
    tar_buf
}

fn encode_xz(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut writer = XzWriter::new(&mut out, XzOptions::default()).unwrap();
    writer.write_all(data).unwrap();
    writer.finish().unwrap();
    out
}

fn encode_bz2(data: &[u8]) -> Vec<u8> {
    let mut encoder = BzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn lists_previews_tests_and_extracts() {
    let tmp = TempDir::new().unwrap();
    let tar_bytes = build_tar_bytes();
    let xz_path = tmp.path().join("sample.tar.xz");
    let bz2_path = tmp.path().join("sample.tar.bz2");
    fs::write(&xz_path, encode_xz(&tar_bytes)).unwrap();
    fs::write(&bz2_path, encode_bz2(&tar_bytes)).unwrap();

    for (path, expected_label) in [(&xz_path, "TAR.XZ"), (&bz2_path, "TAR.BZ2")] {
        let listing = list_archive(path, None).unwrap();
        assert_eq!(listing.format_label, expected_label);
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].path, "pkg/hello.txt");

        let preview = preview_entry(path, "pkg/hello.txt", None).unwrap();
        match preview {
            PreviewContent::Text { text, .. } => assert_eq!(text, "hello tar.xz and tar.bz2\n"),
            other => panic!("expected Text preview, got {other:?}"),
        }

        let summary = test_archive(path, None, &ProgressTracker::noop("test"), &CancelToken::new()).unwrap();
        assert!(summary.ok);

        let out = tmp.path().join(format!("out_{expected_label}"));
        let opts = ExtractOptions {
            archive_path: path.clone(),
            target: ExtractTarget::Custom(out.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        };
        extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("pkg/hello.txt")).unwrap(),
            "hello tar.xz and tar.bz2\n"
        );
    }
}

#[test]
fn detects_by_content() {
    let tmp = TempDir::new().unwrap();
    let tar_bytes = build_tar_bytes();
    for (name, bytes, expected_label) in [
        ("download_xz", encode_xz(&tar_bytes), "TAR.XZ"),
        ("download_bz2", encode_bz2(&tar_bytes), "TAR.BZ2"),
    ] {
        let p = tmp.path().join(name);
        fs::write(&p, bytes).unwrap();
        let listing = list_archive(&p, None).unwrap();
        assert_eq!(listing.format_label, expected_label);
    }
}

#[test]
fn reads_multi_stream() {
    let tmp = TempDir::new().unwrap();
    let tar_bytes = build_tar_bytes();
    let mid = tar_bytes.len() / 2;
    let (a, b) = tar_bytes.split_at(mid);

    let mut xz_multi = encode_xz(a);
    xz_multi.extend_from_slice(&encode_xz(b));
    let mut bz2_multi = encode_bz2(a);
    bz2_multi.extend_from_slice(&encode_bz2(b));

    for (name, bytes) in [("multi.tar.xz", xz_multi), ("multi.tar.bz2", bz2_multi)] {
        let p = tmp.path().join(name);
        fs::write(&p, bytes).unwrap();
        let out = tmp.path().join(format!("out_{name}"));
        let opts = ExtractOptions {
            archive_path: p,
            target: ExtractTarget::Custom(out.clone()),
            password: None,
            selected_entries: vec![],
            overwrite: true,
        };
        extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("pkg/hello.txt")).unwrap(),
            "hello tar.xz and tar.bz2\n"
        );
    }
}

#[test]
fn folder_name_drops_suffix() {
    for name in ["a.tar.xz", "a.txz", "a.tar.bz2", "a.tbz2", "a.tbz"] {
        assert_eq!(archive_folder_stem(Path::new(name)), "a", "{name}");
    }
}

#[test]
fn truncated_xz_is_an_error() {
    let tmp = TempDir::new().unwrap();
    let xz_bytes = encode_xz(&build_tar_bytes());
    let truncated = &xz_bytes[..xz_bytes.len() / 2];
    let p = tmp.path().join("trunc.tar.xz");
    fs::write(&p, truncated).unwrap();

    assert!(test_archive(&p, None, &ProgressTracker::noop("test"), &CancelToken::new()).is_err());
    let opts = ExtractOptions {
        archive_path: p,
        target: ExtractTarget::Custom(tmp.path().join("out")),
        password: None,
        selected_entries: vec![],
        overwrite: true,
    };
    assert!(extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).is_err());
}

#[test]
fn plain_xz_and_creation_are_unsupported() {
    let tmp = TempDir::new().unwrap();
    let p = tmp.path().join("plain.xz");
    fs::write(&p, encode_xz(b"just plain text, not tar")).unwrap();
    let res = list_archive(&p, None);
    assert!(matches!(res, Err(RustyRarError::UnsupportedFormat(_))), "{res:?}");

    let input = tmp.path().join("in.txt");
    fs::write(&input, "x").unwrap();
    for (format, ext) in [
        (ArchiveFormat::TarXz, "tar.xz"),
        (ArchiveFormat::TarBz2, "tar.bz2"),
    ] {
        let opts = CreateOptions {
            inputs: vec![input.clone()],
            output_path: tmp.path().join(format!("out.{ext}")),
            format,
            level: CompressionLevel::Fast,
            password: None,
            threads: 1,
        };
        let res = create_archive(&opts, &ProgressTracker::noop("create"), &CancelToken::new());
        assert!(matches!(res, Err(RustyRarError::UnsupportedFormat(_))), "{format:?}: {res:?}");
    }
}
