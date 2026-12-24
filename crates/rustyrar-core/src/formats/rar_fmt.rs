use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use unrar::Archive;

use crate::formats::{build_listing, make_entry, matches_selection};
use crate::fsutil::create_output_file;
use crate::model::{ArchiveFormat, ArchiveListing, OperationSummary, PreviewContent, TestSummary};
use crate::preview::build_preview;
use crate::progress::{CancelToken, ProgressTracker};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::RustyRarError;

pub fn list_rar(path: &Path, password: Option<&str>) -> Result<ArchiveListing, RustyRarError> {
    let open = match password {
        Some(pw) => Archive::with_password(path, pw).open_for_listing(),
        None => Archive::new(path).open_for_listing(),
    }
    .map_err(map_rar_error)?;

    let mut entries = Vec::new();
    let mut cursor = open;
    while let Some(header) = cursor.read_header().map_err(map_rar_error)? {
        let entry = header.entry();
        let raw_name = entry.filename.to_string_lossy().into_owned();
        if let Ok(norm) = normalize_archive_entry_path(&raw_name) {
            if !norm.is_empty() {
                let modified = format_dos_time(entry.file_time);
                entries.push(make_entry(
                    &norm,
                    entry.is_directory(),
                    entry.unpacked_size,
                    None,
                    modified,
                    entry.is_encrypted(),
                    Some("RAR".to_owned()),
                    Some(entry.file_crc),
                )?);
            }
        }
        cursor = header.skip().map_err(map_rar_error)?;
    }

    build_listing(path, ArchiveFormat::Rar, entries)
}

pub fn extract_rar(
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

    // Quick pass for totals when unencrypted headers are readable
    if let Ok(listing) = list_rar(archive_path, password) {
        tracker.set_totals(listing.entry_count as u64, listing.total_uncompressed);
    }

    let mut cursor = match password {
        Some(pw) => Archive::with_password(archive_path, pw).open_for_processing(),
        None => Archive::new(archive_path).open_for_processing(),
    }
    .map_err(map_rar_error)?;

    while let Some(header) = cursor.read_header().map_err(map_rar_error)? {
        cancel.check()?;
        let entry = header.entry();
        let raw_name = entry.filename.to_string_lossy().into_owned();
        let is_dir = entry.is_directory();
        let unpacked_size = entry.unpacked_size;
        let encrypted = entry.is_encrypted();

        if encrypted && password.is_none() {
            return Err(RustyRarError::PasswordRequired);
        }

        let norm = normalize_archive_entry_path(&raw_name)?;
        if norm.is_empty() || !matches_selection(&norm, selected) {
            cursor = header.skip().map_err(map_rar_error)?;
            continue;
        }

        let target = sanitize_extract_path(dest_dir, &raw_name)?;
        tracker.set_current_file(&norm);

        if is_dir {
            fs::create_dir_all(&target)?;
            cursor = header.skip().map_err(map_rar_error)?;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if target.exists() && !overwrite {
            return Err(RustyRarError::AlreadyExists(target.display().to_string()));
        }

        let mode = rar_unix_mode(entry.file_attr);
        let (data, next) = header.read().map_err(map_rar_error)?;
        let mut out = BufWriter::new(create_output_file(&target, mode)?);
        out.write_all(&data)?;
        out.flush()?;

        tracker.inc_bytes(unpacked_size.max(data.len() as u64));
        tracker.inc_files(1);
        cursor = next;
    }

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::Rar,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
    })
}

pub fn test_rar(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let mut cursor = match password {
        Some(pw) => Archive::with_password(archive_path, pw).open_for_processing(),
        None => Archive::new(archive_path).open_for_processing(),
    }
    .map_err(map_rar_error)?;

    let mut tested = 0u64;
    let mut bytes = 0u64;

    while let Some(header) = cursor.read_header().map_err(map_rar_error)? {
        cancel.check()?;
        let entry = header.entry();
        let raw_name = entry.filename.to_string_lossy().into_owned();
        let is_dir = entry.is_directory();
        if entry.is_encrypted() && password.is_none() {
            return Err(RustyRarError::PasswordRequired);
        }
        let _ = normalize_archive_entry_path(&raw_name)?;
        tracker.set_current_file(&raw_name);
        if is_dir {
            cursor = header.skip().map_err(map_rar_error)?;
        } else {
            let (data, next) = header.read().map_err(map_rar_error)?;
            bytes = bytes.saturating_add(data.len() as u64);
            tracker.inc_bytes(data.len() as u64);
            tested += 1;
            tracker.inc_files(1);
            cursor = next;
        }
    }

    tracker.finish();
    Ok(TestSummary {
        archive_path: archive_path.to_path_buf(),
        format: ArchiveFormat::Rar,
        files_tested: tested,
        bytes_verified: bytes,
        elapsed_ms: tracker.elapsed().as_millis() as u64,
        ok: true,
    })
}

pub fn preview_rar(
    archive_path: &Path,
    entry_path: &str,
    password: Option<&str>,
) -> Result<PreviewContent, RustyRarError> {
    let target_norm = normalize_archive_entry_path(entry_path)?;
    let mut cursor = match password {
        Some(pw) => Archive::with_password(archive_path, pw).open_for_processing(),
        None => Archive::new(archive_path).open_for_processing(),
    }
    .map_err(map_rar_error)?;

    while let Some(header) = cursor.read_header().map_err(map_rar_error)? {
        let entry = header.entry();
        let raw_name = entry.filename.to_string_lossy().into_owned();
        let is_dir = entry.is_directory();
        let total = entry.unpacked_size;
        if let Ok(norm) = normalize_archive_entry_path(&raw_name) {
            if norm == target_norm && !is_dir {
                if entry.is_encrypted() && password.is_none() {
                    return Err(RustyRarError::PasswordRequired);
                }
                let (data, _) = header.read().map_err(map_rar_error)?;
                return Ok(build_preview(&norm, &data, total));
            }
        }
        cursor = header.skip().map_err(map_rar_error)?;
    }

    Err(RustyRarError::EntryNotFound(entry_path.to_owned()))
}

/// UnRAR reports the time in MS-DOS format (local time), not as Unix seconds.
fn format_dos_time(dos: u32) -> Option<String> {
    let date = chrono::NaiveDate::from_ymd_opt(
        1980 + (dos >> 25) as i32,
        (dos >> 21) & 0x0F,
        (dos >> 16) & 0x1F,
    )?;
    let time = date.and_hms_opt((dos >> 11) & 0x1F, (dos >> 5) & 0x3F, (dos & 0x1F) * 2)?;
    Some(time.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn rar_unix_mode(file_attr: u32) -> Option<u32> {
    if file_attr <= 0xFFFF && (file_attr & 0o170000) == 0o100000 && (file_attr & 0o400) != 0 {
        Some(file_attr)
    } else {
        None
    }
}

fn map_rar_error(err: unrar::error::UnrarError) -> RustyRarError {
    use unrar::error::Code;
    match err.code {
        Code::MissingPassword => RustyRarError::PasswordRequired,
        Code::BadPassword => RustyRarError::InvalidPassword,
        _ => RustyRarError::Rar(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{format_dos_time, rar_unix_mode};

    #[test]
    fn dos_time_is_decoded() {
        let dos = (46 << 25) | (12 << 21) | (23 << 16) | (14 << 11) | (45 << 5) | 15;
        assert_eq!(format_dos_time(dos).as_deref(), Some("2026-12-23 14:45:30"));
        assert_eq!(format_dos_time(0), None);
    }

    #[test]
    fn rar_unix_mode_accepts_only_readable_regular_files() {
        assert_eq!(rar_unix_mode(0o100755), Some(0o100755));
        assert_eq!(rar_unix_mode(0x20), None);
        assert_eq!(rar_unix_mode(0o040755), None);
        assert_eq!(rar_unix_mode(0o100000), None);
        assert_eq!(rar_unix_mode(0x0001_81A4), None);
    }
}
