use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{
    ArchiveEntry as Entry, ArchiveReader, ArchiveWriter, EncoderConfiguration, EncoderMethod,
    EntryDecision, Error as LibError, Password,
};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use crate::formats::{
    InputFile, Inputs, build_listing_from_volumes, collect_input_items,
    format_unix_timestamp, from_windows_time, make_entry, matches_selection, unix_seconds,
};
use crate::model::{
    ArchiveFormat, ArchiveListing, CompressionLevel, OperationSummary, PreviewContent, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedReader, TrackedWriter};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::volume::{ArchiveSink, MultiVolumeReader, resolve_volume_set};
use crate::zone_mark::ZoneMark;
use crate::RustyRarError;

pub fn list_7z(path: &Path, password: Option<&str>) -> Result<ArchiveListing, RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mv = MultiVolumeReader::open(&vol_set)?;
    let reader = ArchiveReader::new(mv, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let archive_encrypted = reader.archive().blocks.iter().any(|block| {
        block
            .coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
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
            let modified = f
                .has_last_modified_date
                .then(|| from_windows_time(f.last_modified_date().into()))
                .flatten()
                .and_then(|time| format_unix_timestamp(unix_seconds(time)));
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

    build_listing_from_volumes(&vol_set, ArchiveFormat::SevenZ, entries)
}

/// The first symbolic link in the archive. Its content is only the path that it leads to.
pub(crate) fn first_link(path: &Path) -> Result<Option<String>, RustyRarError> {
    let reader = ArchiveReader::new(File::open(path)?, Password::empty())
        .map_err(|e| map_7z_error(e, false))?;
    // With this bit, the upper half is the Unix mode.
    let is_link = |entry: &&Entry| {
        let attributes = entry.windows_attributes();
        attributes & 0x8000 != 0 && (attributes >> 16) & 0o170_000 == 0o120_000
    };
    Ok(reader.archive().files.iter().find(is_link).map(|entry| entry.name().to_owned()))
}

pub fn create_7z(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    level: CompressionLevel,
    password: Option<&str>,
    volume_size: Option<u64>,
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;

    let Inputs { items, total_bytes, mut skipped } =
        collect_input_items(inputs, output_path, volume_size.is_some())?;
    let file_count = items.iter().filter(|i| !i.is_dir).count() as u64;
    tracker.set_totals(file_count, total_bytes);

    let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
    let mut writer = ArchiveWriter::new(sink).map_err(writing_error)?;
    let base_method: EncoderConfiguration = Lzma2Options::from_level(level.sevenz_level()).into();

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
        let entry = Entry::from_path(&item.disk_path, item.archive_path.clone());
        if item.is_dir {
            writer.push_archive_entry::<File>(entry, None).map_err(writing_error)?;
        } else {
            let mut input = InputFile::open(&item.disk_path)?;
            let data = TrackedReader::new(&mut input, tracker, cancel);
            writer.push_archive_entry(entry, Some(data)).map_err(writing_error)?;
            input.report_changes(&item.archive_path, &mut skipped)?;
            tracker.inc_files(1);
        }
    }

    let sink = writer.finish()?;
    let (final_path, volume_count) = sink.commit(cancel, &mut skipped)?;
    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: final_path,
        format: ArchiveFormat::SevenZ,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count,
        skipped,
        unmarked_files: 0,
    })
}

fn writing_error(err: LibError) -> RustyRarError {
    match err {
        LibError::Io(e, _) => RustyRarError::Io(e),
        err => RustyRarError::SevenZ(err.to_string()),
    }
}

pub fn extract_7z(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
    selected: &[String],
    overwrite: bool,
    mark: &ZoneMark,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    fs::create_dir_all(dest_dir)?;

    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mv = MultiVolumeReader::open(&vol_set)?;
    let mut reader =
        ArchiveReader::new(mv, pw).map_err(|e| map_7z_error(e, password.is_some()))?;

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

    let mut partial_paths: Vec<std::path::PathBuf> = Vec::new();

    let fe_result = reader
        .for_each_entries(|entry, r| {
            if cancel.is_cancelled() {
                return Err(stop("operation cancelled"));
            }
            let raw_name = entry.name().to_owned();
            let norm = normalize_archive_entry_path(&raw_name)
                .map_err(|e| stop(e.to_string()))?;
            if norm.is_empty() || !matches_selection(&norm, &selected_owned) {
                if !entry.is_directory() {
                    io::copy(r, &mut io::sink())?;
                }
                return Ok(true);
            }

            let target = sanitize_extract_path(&dest_owned, &raw_name)
                .map_err(|e| stop(e.to_string()))?;
            tracker.set_current_file(&norm);

            if entry.is_directory() {
                fs::create_dir_all(&target)?;
                return Ok(true);
            }

            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() && !overwrite {
                return Err(stop(format!(
                    "target exists: {}",
                    target.display()
                )));
            }
            let is_new = !target.exists();
            if is_new {
                partial_paths.push(target.clone());
            }

            let mut writer =
                TrackedWriter::new(BufWriter::new(mark.create_file(&target)?), tracker, cancel);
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
        });

    if let Err(_) = &fe_result {
        for p in &partial_paths {
            let _ = fs::remove_file(p);
        }
    }
    fe_result?;

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::SevenZ,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count: vol_set.volume_count(),
        skipped: Vec::new(),
        unmarked_files: 0,
    })
}

pub fn test_7z(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mv = MultiVolumeReader::open(&vol_set)?;
    let mut reader =
        ArchiveReader::new(mv, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut tested = 0u64;
    let mut bytes = 0u64;

    reader
        .for_each_entries(|entry, r| {
            if cancel.is_cancelled() {
                return Err(stop("operation cancelled"));
            }
            let _ = normalize_archive_entry_path(entry.name())
                .map_err(|e| stop(e.to_string()))?;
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
        archive_path: vol_set.first_volume,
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
    let vol_set = resolve_volume_set(archive_path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mv = MultiVolumeReader::open(&vol_set)?;
    let mut reader =
        ArchiveReader::new(mv, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut found: Option<PreviewContent> = None;

    reader
        .for_each_entries_with_decision(|entry, r| {
            if let Ok(norm) = normalize_archive_entry_path(entry.name()) {
                if norm == target_norm && !entry.is_directory() {
                    let mut buf = Vec::new();
                    r.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
                    found = Some(build_preview(&norm, &buf, entry.size));
                    return Ok(EntryDecision::Stop);
                }
            }
            if !entry.is_directory() {
                io::copy(r, &mut io::sink())?;
            }
            Ok(EntryDecision::Continue)
        })
        .map_err(|e| map_7z_error(e, password.is_some()))?;

    found.ok_or_else(|| RustyRarError::EntryNotFound(entry_path.to_owned()))
}

/// An error of ours, to stop the library with.
fn stop(message: impl Into<String>) -> LibError {
    LibError::Other(message.into().into())
}

fn map_7z_error(err: LibError, has_password: bool) -> RustyRarError {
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
