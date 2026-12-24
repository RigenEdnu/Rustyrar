use sevenz_rust::{
    AesEncoderOptions, Password, SevenZArchiveEntry, SevenZMethod, SevenZMethodConfiguration,
    SevenZReader, SevenZWriter,
};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use crate::formats::{build_listing, collect_input_items, make_entry, matches_selection};
use crate::fsutil::create_output_file;
#[cfg(unix)]
use crate::links::{create_links, read_symlink_target, PendingLink};
use crate::model::{
    ArchiveFormat, ArchiveListing, CompressionLevel, OperationSummary, PreviewContent, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedReader, TrackedWriter};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::RustyRarError;

pub fn list_7z(path: &Path, password: Option<&str>) -> Result<ArchiveListing, RustyRarError> {
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let reader = SevenZReader::open(path, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let archive_encrypted = reader.archive().folders.iter().any(|fold| {
        fold.coders
            .iter()
            .any(|c| c.decompression_method_id() == [0x06, 0xf1, 0x07, 0x01])
    });
    let mut entries = Vec::with_capacity(reader.archive().files.len());

    for f in &reader.archive().files {
        if f.name().is_empty() {
            continue;
        }
        if let Ok(norm) = normalize_archive_entry_path(f.name()) {
            if norm.is_empty() {
                continue;
            }
            let modified = if f.has_last_modified_date {
                Some(format!("{:?}", f.last_modified_date))
            } else {
                None
            };
            entries.push(make_entry(
                &norm,
                f.is_directory(),
                f.size,
                None,
                modified,
                archive_encrypted && !f.is_directory(),
                Some("7z/LZMA2".to_owned()),
                if f.has_crc { Some(f.crc as u32) } else { None },
            )?);
        }
    }

    build_listing(path, ArchiveFormat::SevenZ, entries)
}

pub fn create_7z(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    level: CompressionLevel,
    password: Option<&str>,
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

    let mut writer = SevenZWriter::create(output_path).map_err(|e| map_7z_error(e, false))?;
    let base_method = match level {
        CompressionLevel::Store => SevenZMethodConfiguration::new(SevenZMethod::COPY),
        _ => {
            let _preset = level.sevenz_level();
            SevenZMethodConfiguration::new(SevenZMethod::LZMA2)
        }
    };

    if let Some(pw) = password {
        writer.set_content_methods(vec![
            AesEncoderOptions::new(Password::from(pw)).into(),
            base_method,
        ]);
    } else {
        writer.set_content_methods(vec![base_method]);
    }

    for item in items {
        cancel.check()?;
        tracker.set_current_file(&item.archive_path);
        if let Some(target) = &item.symlink_target {
            let mut entry = SevenZArchiveEntry::new();
            entry.name = item.archive_path.clone();
            entry.has_windows_attributes = true;
            entry.windows_attributes = 0x8000 | (0o120777 << 16);
            writer
                .push_archive_entry(entry, Some(target.as_bytes()))
                .map_err(|e| map_7z_error(e, false))?;
            tracker.inc_files(1);
        } else if item.is_dir {
            let entry = SevenZArchiveEntry::from_path(&item.disk_path, item.archive_path.clone());
            writer
                .push_archive_entry::<File>(entry, None)
                .map_err(|e| map_7z_error(e, false))?;
        } else {
            let mut entry = SevenZArchiveEntry::from_path(&item.disk_path, item.archive_path.clone());
            if let Some(m) = item.mode {
                entry.has_windows_attributes = true;
                entry.windows_attributes = 0x8000 | (m << 16);
            }
            let f = TrackedReader::new(File::open(&item.disk_path)?, tracker, cancel);
            writer
                .push_archive_entry(entry, Some(f))
                .map_err(|e| map_7z_error(e, false))?;
            tracker.inc_files(1);
        }
    }

    writer.finish()?;
    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: output_path.to_path_buf(),
        format: ArchiveFormat::SevenZ,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
    })
}

pub fn extract_7z(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
    selected: &[String],
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    fs::create_dir_all(dest_dir)?;

    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SevenZReader::open(archive_path, pw).map_err(|e| map_7z_error(e, password.is_some()))?;

    let total_files = reader
        .archive()
        .files
        .iter()
        .filter(|f| !f.is_directory())
        .count() as u64;
    let total_bytes: u64 = reader.archive().files.iter().map(|f| f.size).sum();
    tracker.set_totals(total_files, total_bytes);

    let dest_owned = dest_dir.to_path_buf();
    let selected_owned = selected.to_vec();
    #[cfg(unix)]
    let mut pending_links: Vec<PendingLink> = Vec::new();
    #[cfg(unix)]
    let mut link_err: Option<RustyRarError> = None;

    reader
        .for_each_entries(|entry, r| {
            if cancel.is_cancelled() {
                return Err(sevenz_rust::Error::other("operation cancelled"));
            }
            let raw_name = entry.name().to_owned();
            let norm = normalize_archive_entry_path(&raw_name)
                .map_err(|e| sevenz_rust::Error::other(e.to_string()))?;
            if norm.is_empty() || !matches_selection(&norm, &selected_owned) {
                if !entry.is_directory() {
                    io::copy(r, &mut io::sink())?;
                }
                return Ok(true);
            }

            #[cfg(unix)]
            if unix_mode(entry).is_some_and(|m| (m & 0o170000) == 0o120000) {
                let res = read_symlink_target(&raw_name, r)
                    .and_then(|target_str| PendingLink::symlink(&raw_name, &target_str));
                match res {
                    Ok(pending) => pending_links.push(pending),
                    Err(e) => {
                        link_err = Some(e);
                        return Ok(false);
                    }
                }
                return Ok(true);
            }

            let target = sanitize_extract_path(&dest_owned, &raw_name)
                .map_err(|e| sevenz_rust::Error::other(e.to_string()))?;
            tracker.set_current_file(&norm);

            if entry.is_directory() {
                fs::create_dir_all(&target)?;
                return Ok(true);
            }

            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() && !overwrite {
                return Err(sevenz_rust::Error::other(format!(
                    "target exists: {}",
                    target.display()
                )));
            }

            let mut writer =
                TrackedWriter::new(BufWriter::new(create_output_file(&target, unix_mode(entry))?), tracker, cancel);
            io::copy(r, &mut writer)?;
            writer.flush()?;
            tracker.inc_files(1);
            Ok(true)
        })
        .map_err(|e| {
            if cancel.is_cancelled() {
                RustyRarError::Cancelled
            } else {
                map_7z_error(e, password.is_some())
            }
        })?;

    #[cfg(unix)]
    if let Some(e) = link_err {
        return Err(e);
    }
    #[cfg(unix)]
    create_links(dest_dir, &pending_links, overwrite, tracker, cancel)?;

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::SevenZ,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
    })
}

pub fn test_7z(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SevenZReader::open(archive_path, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut tested = 0u64;
    let mut bytes = 0u64;

    reader
        .for_each_entries(|entry, r| {
            if cancel.is_cancelled() {
                return Err(sevenz_rust::Error::other("operation cancelled"));
            }
            let _ = normalize_archive_entry_path(entry.name())
                .map_err(|e| sevenz_rust::Error::other(e.to_string()))?;
            tracker.set_current_file(entry.name());
            if !entry.is_directory() {
                let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
                bytes = bytes.saturating_add(io::copy(r, &mut sink)?);
                tested += 1;
                tracker.inc_files(1);
            }
            Ok(true)
        })
        .map_err(|e| {
            if cancel.is_cancelled() {
                RustyRarError::Cancelled
            } else {
                map_7z_error(e, password.is_some())
            }
        })?;

    tracker.finish();
    Ok(TestSummary {
        archive_path: archive_path.to_path_buf(),
        format: ArchiveFormat::SevenZ,
        files_tested: tested,
        bytes_verified: bytes,
        elapsed_ms: tracker.elapsed().as_millis() as u64,
        ok: true,
    })
}

pub fn preview_7z(
    archive_path: &Path,
    entry_path: &str,
    password: Option<&str>,
) -> Result<PreviewContent, RustyRarError> {
    let target_norm = normalize_archive_entry_path(entry_path)?;
    let max_bytes = max_preview_bytes_for_entry(&target_norm);
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SevenZReader::open(archive_path, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut found: Option<PreviewContent> = None;

    reader
        .for_each_entries(|entry, r| {
            if let Ok(norm) = normalize_archive_entry_path(entry.name()) {
                if norm == target_norm && !entry.is_directory() {
                    let mut buf = Vec::new();
                    r.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
                    found = Some(build_preview(&norm, &buf, entry.size));
                    return Ok(false);
                }
            }
            if !entry.is_directory() {
                io::copy(r, &mut io::sink())?;
            }
            Ok(true)
        })
        .map_err(|e| map_7z_error(e, password.is_some()))?;

    found.ok_or_else(|| RustyRarError::EntryNotFound(entry_path.to_owned()))
}

pub(crate) fn unix_mode(entry: &SevenZArchiveEntry) -> Option<u32> {
    if entry.has_windows_attributes && (entry.windows_attributes & 0x8000) != 0 {
        Some(entry.windows_attributes >> 16)
    } else {
        None
    }
}

fn map_7z_error(err: sevenz_rust::Error, has_password: bool) -> RustyRarError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("password") || lower.contains("maybe bad password") {
        if has_password {
            RustyRarError::InvalidPassword
        } else {
            RustyRarError::PasswordRequired
        }
    } else if lower.contains("unsafe") || lower.contains("traversal") {
        RustyRarError::UnsafePath {
            entry: String::new(),
            reason: msg,
        }
    } else {
        RustyRarError::SevenZ(msg)
    }
}
