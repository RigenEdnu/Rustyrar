use rayon::prelude::*;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::formats::{build_listing, collect_input_items, make_entry, matches_selection};
use crate::fsutil::create_output_file;
#[cfg(unix)]
use crate::links::{create_links, read_symlink_target, PendingLink};
use crate::model::{
    ArchiveFormat, ArchiveListing, CompressionLevel, OperationSummary, PreviewContent, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedWriter};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::RustyRarError;

pub fn list_zip(path: &Path, password: Option<&str>) -> Result<ArchiveListing, RustyRarError> {
    let file = BufReader::new(File::open(path)?);
    let mut archive = ZipArchive::new(file)?;
    let mut entries = Vec::with_capacity(archive.len());

    for i in 0..archive.len() {
        let mut need_decrypt = false;
        let mut meta = match archive.by_index(i) {
            Ok(entry) => Some((
                entry.name()?.into_owned(),
                entry.is_dir(),
                entry.size(),
                Some(entry.compressed_size()),
                format_zip_time(entry.last_modified()),
                entry.encrypted(),
                Some(format!("{:?}", entry.compression())),
                Some(entry.crc32()),
            )),
            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                need_decrypt = true;
                None
            }
            Err(e) => return Err(e.into()),
        };

        if need_decrypt {
            if let Some(pw) = password {
                let entry = archive
                    .by_index_decrypt(i, pw.as_bytes())
                    .map_err(map_zip_decrypt_error)?;
                meta = Some((
                    entry.name()?.into_owned(),
                    entry.is_dir(),
                    entry.size(),
                    Some(entry.compressed_size()),
                    format_zip_time(entry.last_modified()),
                    true,
                    Some(format!("{:?}", entry.compression())),
                    Some(entry.crc32()),
                ));
            } else {
                let name = match archive.name_for_index(i) {
                    Some(Ok(n)) => n.into_owned(),
                    _ => String::new(),
                };
                if let Ok(norm) = normalize_archive_entry_path(&name) {
                    if !norm.is_empty() {
                        entries.push(make_entry(
                            &norm,
                            name.ends_with('/'),
                            0,
                            None,
                            None,
                            true,
                            Some("Encrypted".to_owned()),
                            None,
                        )?);
                    }
                }
                continue;
            }
        }

        let Some((raw_name, is_dir, size, compressed_size, modified, encrypted, method, crc32)) =
            meta
        else {
            continue;
        };

        if let Ok(norm) = normalize_archive_entry_path(&raw_name) {
            if norm.is_empty() {
                continue;
            }
            entries.push(make_entry(
                &norm,
                is_dir,
                size,
                compressed_size,
                modified,
                encrypted,
                method,
                crc32,
            )?);
        }
    }

    build_listing(path, ArchiveFormat::Zip, entries)
}

enum PreparedZipPayload {
    Symlink(String),
    InMemory(Vec<u8>),
    StreamFromDisk,
}

struct PreparedZipEntry {
    archive_path: String,
    disk_path: std::path::PathBuf,
    is_dir: bool,
    mode: Option<u32>,
    payload: PreparedZipPayload,
}

/// Create a `.zip` archive with Rayon parallel file loading + optional AES-256 encryption.
pub fn create_zip(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    level: CompressionLevel,
    password: Option<&str>,
    threads: usize,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let (items, total_bytes) = collect_input_items(inputs)?;
    let file_count = items.iter().filter(|i| !i.is_dir).count() as u64;
    tracker.set_totals(file_count, total_bytes);

    let pool = build_rayon_pool(threads)?;
    const PARALLEL_READ_CAP: u64 = 16 * 1024 * 1024;
    let prepared: Vec<PreparedZipEntry> = pool.install(|| {
        items
            .par_iter()
            .map(|item| {
                cancel.check()?;
                if let Some(target) = &item.symlink_target {
                    return Ok(PreparedZipEntry {
                        archive_path: item.archive_path.clone(),
                        disk_path: item.disk_path.clone(),
                        is_dir: false,
                        mode: item.mode,
                        payload: PreparedZipPayload::Symlink(target.clone()),
                    });
                }
                if item.is_dir {
                    return Ok(PreparedZipEntry {
                        archive_path: item.archive_path.clone(),
                        disk_path: item.disk_path.clone(),
                        is_dir: true,
                        mode: item.mode,
                        payload: PreparedZipPayload::StreamFromDisk,
                    });
                }
                if item.size <= PARALLEL_READ_CAP {
                    let data = fs::read(&item.disk_path)?;
                    Ok(PreparedZipEntry {
                        archive_path: item.archive_path.clone(),
                        disk_path: item.disk_path.clone(),
                        is_dir: false,
                        mode: item.mode,
                        payload: PreparedZipPayload::InMemory(data),
                    })
                } else {
                    Ok(PreparedZipEntry {
                        archive_path: item.archive_path.clone(),
                        disk_path: item.disk_path.clone(),
                        is_dir: false,
                        mode: item.mode,
                        payload: PreparedZipPayload::StreamFromDisk,
                    })
                }
            })
            .collect::<Result<Vec<_>, RustyRarError>>()
    })?;

    let out_file = BufWriter::with_capacity(1024 * 1024, File::create(output_path)?);
    let mut writer = ZipWriter::new(out_file);

    let base_options = if level == CompressionLevel::Store {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    } else {
        SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(level.zip_level()))
    };

    let file_options = if let Some(pw) = password {
        base_options.with_aes_encryption(AesMode::Aes256, pw)
    } else {
        base_options
    };

    for entry in prepared {
        cancel.check()?;
        tracker.set_current_file(&entry.archive_path);
        if entry.is_dir {
            writer.add_directory(&entry.archive_path, SimpleFileOptions::default())?;
            continue;
        }

        let entry_options = match entry.mode {
            Some(m) => file_options.unix_permissions(m),
            None => file_options,
        };

        match entry.payload {
            PreparedZipPayload::Symlink(target) => {
                writer.add_symlink(&entry.archive_path, target, file_options)?;
                tracker.inc_files(1);
            }
            PreparedZipPayload::InMemory(data) => {
                writer.start_file(&entry.archive_path, entry_options)?;
                let mut tw = TrackedWriter::new(&mut writer, tracker, cancel);
                tw.write_all(&data)?;
                tracker.inc_files(1);
            }
            PreparedZipPayload::StreamFromDisk => {
                let opts = if fs::metadata(&entry.disk_path)?.len() > u32::MAX as u64 {
                    entry_options.large_file(true)
                } else {
                    entry_options
                };
                writer.start_file(&entry.archive_path, opts)?;
                let mut f = BufReader::with_capacity(1024 * 1024, File::open(&entry.disk_path)?);
                let mut tw = TrackedWriter::new(&mut writer, tracker, cancel);
                let mut buf = vec![0u8; 1024 * 1024];
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    tw.write_all(&buf[..n])?;
                }
                tracker.inc_files(1);
            }
        }
    }

    writer.finish()?;
    tracker.finish();
    let snap = tracker.snapshot();

    Ok(OperationSummary {
        output_path: output_path.to_path_buf(),
        format: ArchiveFormat::Zip,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
    })
}

/// Extract a `.zip` archive in parallel using Rayon worker-local `ZipArchive` handles,
/// enforcing Zip-Slip protection on every entry.
pub fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
    selected: &[String],
    overwrite: bool,
    threads: usize,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    fs::create_dir_all(dest_dir)?;

    let mut index_archive = ZipArchive::new(BufReader::new(File::open(archive_path)?))?;
    let mut file_indices: Vec<usize> = Vec::new();
    #[cfg(unix)]
    let mut pending_links: Vec<PendingLink> = Vec::new();
    let mut total_bytes = 0u64;

    for i in 0..index_archive.len() {
        cancel.check()?;
        let mut need_decrypt = false;
        let basic = match index_archive.by_index(i) {
            Ok(e) => {
                #[cfg(unix)]
                let is_symlink = e.is_symlink();
                #[cfg(not(unix))]
                let is_symlink = false;
                Some((e.name()?.into_owned(), e.is_dir(), e.size(), is_symlink))
            }
            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                need_decrypt = true;
                None
            }
            Err(e) => return Err(e.into()),
        };

        let (raw_name, is_dir, size, is_symlink) = if need_decrypt {
            let pw = password.ok_or(RustyRarError::PasswordRequired)?;
            let mut e = index_archive
                .by_index_decrypt(i, pw.as_bytes())
                .map_err(map_zip_decrypt_error)?;
            let raw_name = e.name()?.into_owned();
            let is_dir = e.is_dir();
            let size = e.size();
            #[cfg(unix)]
            let is_symlink = e.is_symlink();
            #[cfg(not(unix))]
            let is_symlink = false;
            #[cfg(unix)]
            if is_symlink {
                let norm = normalize_archive_entry_path(&raw_name)?;
                if !norm.is_empty() && matches_selection(&norm, selected) {
                    let target_str = read_symlink_target(&raw_name, &mut e)?;
                    pending_links.push(PendingLink::symlink(&raw_name, &target_str)?);
                }
                continue;
            }
            (raw_name, is_dir, size, is_symlink)
        } else {
            basic.ok_or_else(|| RustyRarError::InvalidInput("missing zip entry metadata".to_owned()))?
        };

        let norm = normalize_archive_entry_path(&raw_name)?;
        if norm.is_empty() || !matches_selection(&norm, selected) {
            continue;
        }
        #[cfg(unix)]
        if is_symlink {
            let mut e = index_archive.by_index(i)?;
            let target_str = read_symlink_target(&raw_name, &mut e)?;
            pending_links.push(PendingLink::symlink(&raw_name, &target_str)?);
            continue;
        }
        let _ = is_symlink;
        let target = sanitize_extract_path(dest_dir, &raw_name)?;
        if is_dir {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() && !overwrite {
                return Err(RustyRarError::AlreadyExists(target.display().to_string()));
            }
            total_bytes = total_bytes.saturating_add(size);
            file_indices.push(i);
        }
    }

    #[cfg(unix)]
    let total_count = file_indices.len() as u64 + pending_links.len() as u64;
    #[cfg(not(unix))]
    let total_count = file_indices.len() as u64;
    tracker.set_totals(total_count, total_bytes);

    let pool = build_rayon_pool(threads)?;
    let pw_owned = password.map(str::to_owned);

    pool.install(|| {
        file_indices
            .par_chunks(16)
            .try_for_each(|chunk| -> Result<(), RustyRarError> {
                let mut local_archive = ZipArchive::new(BufReader::with_capacity(
                    1024 * 1024,
                    File::open(archive_path)?,
                ))?;
                let mut copy_buf = vec![0u8; 1024 * 1024];
                for &idx in chunk {
                    cancel.check()?;
                    let mut entry = if let Some(pw) = pw_owned.as_deref() {
                        local_archive
                            .by_index_decrypt(idx, pw.as_bytes())
                            .map_err(map_zip_decrypt_error)?
                    } else {
                        match local_archive.by_index(idx) {
                            Ok(e) => e,
                            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                                return Err(RustyRarError::PasswordRequired);
                            }
                            Err(e) => return Err(e.into()),
                        }
                    };

                    let raw_name = entry.name()?.into_owned();
                    let target = sanitize_extract_path(dest_dir, &raw_name)?;
                    tracker.set_current_file(&raw_name);
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mode = entry.unix_mode();
                    let mut writer = TrackedWriter::new(
                        BufWriter::with_capacity(1024 * 1024, create_output_file(&target, mode)?),
                        tracker,
                        cancel,
                    );
                    loop {
                        let n = entry.read(&mut copy_buf)?;
                        if n == 0 {
                            break;
                        }
                        writer.write_all(&copy_buf[..n])?;
                    }
                    writer.flush()?;
                    tracker.inc_files(1);
                }
                Ok(())
            })
    })?;

    #[cfg(unix)]
    create_links(dest_dir, &pending_links, overwrite, tracker, cancel)?;

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::Zip,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
    })
}

pub fn test_zip(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let mut archive = ZipArchive::new(BufReader::new(File::open(archive_path)?))?;
    let total_files = archive.len() as u64;
    tracker.set_totals(total_files, 0);
    let mut tested = 0u64;
    let mut bytes = 0u64;

    for i in 0..archive.len() {
        cancel.check()?;
        let mut entry = if let Some(pw) = password {
            archive
                .by_index_decrypt(i, pw.as_bytes())
                .map_err(map_zip_decrypt_error)?
        } else {
            match archive.by_index(i) {
                Ok(e) => e,
                Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                    return Err(RustyRarError::PasswordRequired);
                }
                Err(e) => return Err(e.into()),
            }
        };
        let raw_name = entry.name()?.into_owned();
        let _ = normalize_archive_entry_path(&raw_name)?;
        tracker.set_current_file(&raw_name);
        if !entry.is_dir() {
            let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
            bytes = bytes.saturating_add(io::copy(&mut entry, &mut sink)?);
            tested += 1;
            tracker.inc_files(1);
        }
    }

    tracker.finish();
    Ok(TestSummary {
        archive_path: archive_path.to_path_buf(),
        format: ArchiveFormat::Zip,
        files_tested: tested,
        bytes_verified: bytes,
        elapsed_ms: tracker.elapsed().as_millis() as u64,
        ok: true,
    })
}

pub fn preview_zip(
    archive_path: &Path,
    entry_path: &str,
    password: Option<&str>,
) -> Result<PreviewContent, RustyRarError> {
    let target_norm = normalize_archive_entry_path(entry_path)?;
    let max_bytes = max_preview_bytes_for_entry(&target_norm);
    let mut archive = ZipArchive::new(BufReader::new(File::open(archive_path)?))?;

    for i in 0..archive.len() {
        let name_matches = matches!(
            archive.name_for_index(i),
            Some(Ok(n)) if normalize_archive_entry_path(n.as_ref()).is_ok_and(|norm| norm == target_norm)
        );
        if !name_matches {
            continue;
        }
        let entry = if let Some(pw) = password {
            archive
                .by_index_decrypt(i, pw.as_bytes())
                .map_err(map_zip_decrypt_error)?
        } else {
            match archive.by_index(i) {
                Ok(e) => e,
                Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                    return Err(RustyRarError::PasswordRequired);
                }
                Err(e) => return Err(e.into()),
            }
        };

        if entry.is_dir() {
            return Err(RustyRarError::InvalidInput(
                "cannot preview a directory entry".to_owned(),
            ));
        }

        let total = entry.size();
        let mut buf = Vec::new();
        entry.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
        return Ok(build_preview(&target_norm, &buf, total));
    }

    Err(RustyRarError::EntryNotFound(entry_path.to_owned()))
}

fn map_zip_decrypt_error(err: zip::result::ZipError) -> RustyRarError {
    match err {
        zip::result::ZipError::InvalidPassword => RustyRarError::InvalidPassword,
        zip::result::ZipError::UnsupportedArchive(msg)
            if msg.to_ascii_lowercase().contains("password") =>
        {
            RustyRarError::PasswordRequired
        }
        other => other.into(),
    }
}

fn format_zip_time(dt: Option<zip::DateTime>) -> Option<String> {
    let dt = dt?;
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    ))
}

pub fn build_rayon_pool(threads: usize) -> Result<rayon::ThreadPool, RustyRarError> {
    let mut builder = rayon::ThreadPoolBuilder::new();
    if threads > 0 {
        builder = builder.num_threads(threads);
    }
    builder
        .build()
        .map_err(|e| RustyRarError::Other(format!("failed to initialize worker pool: {e}")))
}
