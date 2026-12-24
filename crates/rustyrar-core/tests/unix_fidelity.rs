#![cfg(unix)]

use rustyrar_core::{
    ArchiveFormat, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget,
    OperationSummary, ProgressTracker, RustyRarError, create_archive, extract_archive,
    list_archive,
};
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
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

fn build_symlink_tar(path: &Path) {
    let file = fs::File::create(path).unwrap();
    let mut builder = tar::Builder::new(file);
    let data = b"#!/bin/sh\necho hi\n";
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    builder.append_data(&mut header, "pkg/run.sh", &data[..]).unwrap();

    let mut link_hdr = tar::Header::new_gnu();
    link_hdr.set_entry_type(tar::EntryType::Symlink);
    link_hdr.set_mode(0o777);
    link_hdr.set_size(0);
    link_hdr.set_cksum();
    builder.append_link(&mut link_hdr, "pkg/link", "run.sh").unwrap();

    let mut up_hdr = tar::Header::new_gnu();
    up_hdr.set_entry_type(tar::EntryType::Symlink);
    up_hdr.set_mode(0o777);
    up_hdr.set_size(0);
    up_hdr.set_cksum();
    builder.append_link(&mut up_hdr, "pkg/up/l", "../run.sh").unwrap();
    builder.finish().unwrap();
}

fn build_symlink_zip(path: &Path) {
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    writer.start_file("pkg/run.sh", opts).unwrap();
    writer.write_all(b"#!/bin/sh\necho hi\n").unwrap();
    writer.add_symlink("pkg/link", "run.sh", zip::write::SimpleFileOptions::default()).unwrap();
    writer.add_symlink("pkg/up/l", "../run.sh", zip::write::SimpleFileOptions::default()).unwrap();
    writer.finish().unwrap();
}

fn build_symlink_7z(path: &Path) {
    let mut writer = sevenz_rust::SevenZWriter::create(path).unwrap();
    let mut file_entry = sevenz_rust::SevenZArchiveEntry::new();
    file_entry.name = "pkg/run.sh".to_owned();
    file_entry.has_windows_attributes = true;
    file_entry.windows_attributes = 0x8000 | (0o100755 << 16);
    writer.push_archive_entry(file_entry, Some(&b"#!/bin/sh\necho hi\n"[..])).unwrap();

    for (name, target) in [("pkg/link", "run.sh"), ("pkg/up/l", "../run.sh")] {
        let mut link_entry = sevenz_rust::SevenZArchiveEntry::new();
        link_entry.name = name.to_owned();
        link_entry.has_windows_attributes = true;
        link_entry.windows_attributes = 0x8000 | (0o120777 << 16);
        writer.push_archive_entry(link_entry, Some(target.as_bytes())).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn extracts_symlinks() {
    let tmp = TempDir::new().unwrap();
    let tar_p = tmp.path().join("a.tar");
    let zip_p = tmp.path().join("a.zip");
    let sz_p = tmp.path().join("a.7z");
    build_symlink_tar(&tar_p);
    build_symlink_zip(&zip_p);
    build_symlink_7z(&sz_p);

    for (label, archive) in [("tar", tar_p), ("zip", zip_p), ("7z", sz_p)] {
        let out = tmp.path().join(format!("out_{label}"));
        extract(&archive, &out, None).unwrap();
        assert_eq!(fs::read_link(out.join("pkg/link")).unwrap(), Path::new("run.sh"), "{label}");
        assert_eq!(fs::read_link(out.join("pkg/up/l")).unwrap(), Path::new("../run.sh"), "{label}");
        assert_eq!(fs::read_to_string(out.join("pkg/link")).unwrap(), "#!/bin/sh\necho hi\n", "{label}");
        assert_eq!(fs::read_to_string(out.join("pkg/up/l")).unwrap(), "#!/bin/sh\necho hi\n", "{label}");
    }
}

#[test]
fn rejects_unsafe_symlinks() {
    let tmp = TempDir::new().unwrap();
    for bad_target in ["/etc/passwd", "../../x", "b/../../x"] {
        let tar_p = tmp.path().join("bad.tar");
        {
            let file = fs::File::create(&tar_p).unwrap();
            let mut builder = tar::Builder::new(file);
            let mut hdr = tar::Header::new_gnu();
            hdr.set_entry_type(tar::EntryType::Symlink);
            hdr.set_mode(0o777);
            hdr.set_size(0);
            hdr.set_cksum();
            builder.append_link(&mut hdr, "pkg/l", bad_target).unwrap();
            builder.finish().unwrap();
        }
        let out = tmp.path().join("out_tar");
        let _ = fs::remove_dir_all(&out);
        let res = extract(&tar_p, &out, None);
        assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })), "tar {bad_target}: {res:?}");
        assert!(!out.join("pkg/l").exists());

        let zip_p = tmp.path().join("bad.zip");
        {
            let file = fs::File::create(&zip_p).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer.add_symlink("pkg/l", bad_target, zip::write::SimpleFileOptions::default()).unwrap();
            writer.finish().unwrap();
        }
        let out = tmp.path().join("out_zip");
        let _ = fs::remove_dir_all(&out);
        let res = extract(&zip_p, &out, None);
        assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })), "zip {bad_target}: {res:?}");
        assert!(!out.join("pkg/l").exists());

        let sz_p = tmp.path().join("bad.7z");
        {
            let mut writer = sevenz_rust::SevenZWriter::create(&sz_p).unwrap();
            let mut link_entry = sevenz_rust::SevenZArchiveEntry::new();
            link_entry.name = "pkg/l".to_owned();
            link_entry.has_windows_attributes = true;
            link_entry.windows_attributes = 0x8000 | (0o120777 << 16);
            writer.push_archive_entry(link_entry, Some(bad_target.as_bytes())).unwrap();
            writer.finish().unwrap();
        }
        let out = tmp.path().join("out_7z");
        let _ = fs::remove_dir_all(&out);
        let res = extract(&sz_p, &out, None);
        assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })), "7z {bad_target}: {res:?}");
        assert!(!out.join("pkg/l").exists());
    }
}

#[test]
fn rejects_link_below_link() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("nested.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let mut dir_hdr = tar::Header::new_gnu();
        dir_hdr.set_entry_type(tar::EntryType::Directory);
        dir_hdr.set_mode(0o755);
        dir_hdr.set_size(0);
        dir_hdr.set_cksum();
        builder.append_data(&mut dir_hdr, "real/", &[][..]).unwrap();

        let mut d_hdr = tar::Header::new_gnu();
        d_hdr.set_entry_type(tar::EntryType::Symlink);
        d_hdr.set_mode(0o777);
        d_hdr.set_size(0);
        d_hdr.set_cksum();
        builder.append_link(&mut d_hdr, "d", "real").unwrap();

        let mut l_hdr = tar::Header::new_gnu();
        l_hdr.set_entry_type(tar::EntryType::Symlink);
        l_hdr.set_mode(0o777);
        l_hdr.set_size(0);
        l_hdr.set_cksum();
        builder.append_link(&mut l_hdr, "d/l", "x").unwrap();
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    let res = extract(&archive, &out, None);
    assert!(matches!(res, Err(RustyRarError::UnsafePath { .. })), "{res:?}");
    assert!(!out.join("real/l").exists());
}

#[test]
fn files_never_written_through_archive_link() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("order.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let mut d_hdr = tar::Header::new_gnu();
        d_hdr.set_entry_type(tar::EntryType::Symlink);
        d_hdr.set_mode(0o777);
        d_hdr.set_size(0);
        d_hdr.set_cksum();
        builder.append_link(&mut d_hdr, "d", "real").unwrap();

        let data = b"pwn";
        let mut f_hdr = tar::Header::new_gnu();
        f_hdr.set_size(data.len() as u64);
        f_hdr.set_mode(0o644);
        f_hdr.set_cksum();
        builder.append_data(&mut f_hdr, "d/f", &data[..]).unwrap();

        let mut dir_hdr = tar::Header::new_gnu();
        dir_hdr.set_entry_type(tar::EntryType::Directory);
        dir_hdr.set_mode(0o755);
        dir_hdr.set_size(0);
        dir_hdr.set_cksum();
        builder.append_data(&mut dir_hdr, "real/", &[][..]).unwrap();
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    let res = extract(&archive, &out, None);
    assert!(res.is_err(), "expected error, got {res:?}");
    assert!(!out.join("real/f").exists());
}

#[test]
fn extracts_hardlinks() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("hard.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let data = b"shared content";
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(data.len() as u64);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        builder.append_data(&mut hdr, "a", &data[..]).unwrap();

        let mut hl = tar::Header::new_gnu();
        hl.set_entry_type(tar::EntryType::Link);
        hl.set_size(0);
        hl.set_cksum();
        builder.append_link(&mut hl, "sub/b", "a").unwrap();
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    assert_eq!(fs::read_to_string(out.join("sub/b")).unwrap(), "shared content");
}

#[test]
fn rejects_bad_hardlinks() {
    let tmp = TempDir::new().unwrap();
    for source in ["missing", "../x"] {
        let archive = tmp.path().join("bad_hl.tar");
        {
            let file = fs::File::create(&archive).unwrap();
            let mut builder = tar::Builder::new(file);
            let mut hl = tar::Header::new_gnu();
            hl.set_entry_type(tar::EntryType::Link);
            hl.set_size(0);
            hl.set_cksum();
            builder.append_link(&mut hl, "sub/b", source).unwrap();
            builder.finish().unwrap();
        }
        let out = tmp.path().join("out");
        let _ = fs::remove_dir_all(&out);
        let res = extract(&archive, &out, None);
        assert!(res.is_err(), "expected error for hardlink to {source}");
    }
}

#[test]
fn selection_applies_to_links() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("sel.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        for name in ["keep", "skip"] {
            let mut hdr = tar::Header::new_gnu();
            hdr.set_entry_type(tar::EntryType::Symlink);
            hdr.set_mode(0o777);
            hdr.set_size(0);
            hdr.set_cksum();
            builder.append_link(&mut hdr, name, "target").unwrap();
        }
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    let opts = ExtractOptions {
        archive_path: archive,
        target: ExtractTarget::Custom(out.clone()),
        password: None,
        selected_entries: vec!["keep".to_owned()],
        overwrite: true,
    };
    extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new()).unwrap();
    assert!(fs::symlink_metadata(out.join("keep")).is_ok());
    assert!(fs::symlink_metadata(out.join("skip")).is_err());
}

#[test]
fn existing_link_needs_overwrite() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("one.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let mut hdr = tar::Header::new_gnu();
        hdr.set_entry_type(tar::EntryType::Symlink);
        hdr.set_mode(0o777);
        hdr.set_size(0);
        hdr.set_cksum();
        builder.append_link(&mut hdr, "l", "target").unwrap();
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    let opts = ExtractOptions {
        archive_path: archive,
        target: ExtractTarget::Custom(out),
        password: None,
        selected_entries: vec![],
        overwrite: false,
    };
    let res = extract_archive(&opts, 1, &ProgressTracker::noop("extract"), &CancelToken::new());
    assert!(matches!(res, Err(RustyRarError::AlreadyExists(_))), "{res:?}");
}

#[test]
fn reextract_over_previous_result() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("re.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let data = b"v2";
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(data.len() as u64);
        hdr.set_mode(0o444);
        hdr.set_cksum();
        builder.append_data(&mut hdr, "f.txt", &data[..]).unwrap();

        let mut l_hdr = tar::Header::new_gnu();
        l_hdr.set_entry_type(tar::EntryType::Symlink);
        l_hdr.set_mode(0o777);
        l_hdr.set_size(0);
        l_hdr.set_cksum();
        builder.append_link(&mut l_hdr, "l", "f.txt").unwrap();
        builder.finish().unwrap();
    }
    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    extract(&archive, &out, None).unwrap();
    assert_eq!(fs::read_to_string(out.join("l")).unwrap(), "v2");
}

#[test]
fn destination_behind_symlink() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("dest.tar");
    build_symlink_tar(&archive);
    let realdir = tmp.path().join("realdir");
    fs::create_dir(&realdir).unwrap();
    let alias = tmp.path().join("alias");
    symlink(&realdir, &alias).unwrap();

    extract(&archive, &alias, None).unwrap();
    assert_eq!(fs::read_link(alias.join("pkg/link")).unwrap(), Path::new("run.sh"));
}

#[test]
fn skips_pax_global_header() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("gh.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let pax_data = b"52 comment=0123456789abcdef0123456789abcdef01234567\n";
        let mut pax = tar::Header::new_ustar();
        pax.set_entry_type(tar::EntryType::XGlobalHeader);
        pax.set_size(pax_data.len() as u64);
        pax.set_cksum();
        builder.append_data(&mut pax, "pax_global_header", &pax_data[..]).unwrap();

        let data = b"hello";
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(data.len() as u64);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        builder.append_data(&mut hdr, "hello.txt", &data[..]).unwrap();
        builder.finish().unwrap();
    }

    let listing = list_archive(&archive, None).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, "hello.txt");

    let out = tmp.path().join("out");
    extract(&archive, &out, None).unwrap();
    assert!(!out.join("pax_global_header").exists());
    assert_eq!(fs::read_to_string(out.join("hello.txt")).unwrap(), "hello");
}

#[test]
fn symlinks_survive_roundtrip() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("f"), "hello").unwrap();
        symlink("f", src.join("link")).unwrap();
        symlink("sub", src.join("dirlink")).unwrap();
        symlink("nothing", src.join("broken")).unwrap();

        let archive = tmp.path().join(format!("s.{}", format.extension()));
        create(vec![src], &archive, format, None).unwrap();

        let out = tmp.path().join("out");
        extract(&archive, &out, None).unwrap();
        assert_eq!(fs::read_link(out.join("pkg/link")).unwrap(), Path::new("f"), "{format:?}");
        assert_eq!(fs::read_link(out.join("pkg/dirlink")).unwrap(), Path::new("sub"), "{format:?}");
        assert_eq!(fs::read_link(out.join("pkg/broken")).unwrap(), Path::new("nothing"), "{format:?}");
    }
}

#[test]
fn encrypted_symlinks_survive_roundtrip() {
    for format in [ArchiveFormat::Zip, ArchiveFormat::SevenZ] {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("f"), "secret data").unwrap();
        symlink("f", src.join("link")).unwrap();
        symlink("sub", src.join("dirlink")).unwrap();
        symlink("nothing", src.join("broken")).unwrap();

        let archive = tmp.path().join(format!("enc.{}", format.extension()));
        create(vec![src], &archive, format, Some("secret")).unwrap();

        let out = tmp.path().join("out");
        extract(&archive, &out, Some("secret")).unwrap();
        assert_eq!(fs::read_link(out.join("pkg/link")).unwrap(), Path::new("f"), "{format:?}");
        assert_eq!(fs::read_link(out.join("pkg/dirlink")).unwrap(), Path::new("sub"), "{format:?}");
        assert_eq!(fs::read_link(out.join("pkg/broken")).unwrap(), Path::new("nothing"), "{format:?}");
    }
}

#[test]
fn outside_file_link_is_stored_as_content() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let outside = tmp.path().join("outside.txt");
        fs::write(&outside, "from outside").unwrap();

        let src = tmp.path().join("pkg");
        fs::create_dir(&src).unwrap();
        symlink(&outside, src.join("abs")).unwrap();
        symlink("../outside.txt", src.join("rel")).unwrap();

        let archive = tmp.path().join(format!("out_f.{}", format.extension()));
        create(vec![src], &archive, format, None).unwrap();

        let out = tmp.path().join("out");
        extract(&archive, &out, None).unwrap();
        assert!(fs::symlink_metadata(out.join("pkg/abs")).unwrap().file_type().is_file(), "{format:?}");
        assert!(fs::symlink_metadata(out.join("pkg/rel")).unwrap().file_type().is_file(), "{format:?}");
        assert_eq!(fs::read_to_string(out.join("pkg/abs")).unwrap(), "from outside", "{format:?}");
        assert_eq!(fs::read_to_string(out.join("pkg/rel")).unwrap(), "from outside", "{format:?}");
    }
}

#[test]
fn outside_dir_link_is_an_error() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let outside_dir = tmp.path().join("outside_dir");
        fs::create_dir(&outside_dir).unwrap();

        let src = tmp.path().join("pkg");
        fs::create_dir(&src).unwrap();
        symlink(&outside_dir, src.join("abs")).unwrap();

        let archive = tmp.path().join(format!("out_d.{}", format.extension()));
        let res = create(vec![src], &archive, format, None);
        match res {
            Err(RustyRarError::InvalidInput(msg)) => {
                assert!(msg.contains("pkg/abs"), "{format:?}: {msg}");
            }
            other => panic!("expected InvalidInput for {format:?}, got {other:?}"),
        }
    }
}

#[test]
fn selected_directory_link_is_followed() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let pkg = tmp.path().join("pkg");
        fs::create_dir(&pkg).unwrap();
        fs::write(pkg.join("f"), "inside").unwrap();
        let alias = tmp.path().join("alias");
        symlink(&pkg, &alias).unwrap();

        let archive = tmp.path().join(format!("sel_d.{}", format.extension()));
        create(vec![alias], &archive, format, None).unwrap();

        let out = tmp.path().join("out");
        extract(&archive, &out, None).unwrap();
        assert_eq!(fs::read_to_string(out.join("alias/f")).unwrap(), "inside", "{format:?}");
    }
}

#[test]
fn fifo_is_an_error() {
    for format in FORMATS {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir(&src).unwrap();
        let pipe = src.join("pipe");
        let status = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(status.success());

        let archive = tmp.path().join(format!("fifo.{}", format.extension()));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(create(vec![src], &archive, format, None));
        });
        let res = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("hung on FIFO for {format:?}"));
        match res {
            Err(RustyRarError::InvalidInput(msg)) => {
                assert!(msg.contains("pipe"), "{format:?}: {msg}");
            }
            other => panic!("expected InvalidInput for {format:?}, got {other:?}"),
        }
    }
}
