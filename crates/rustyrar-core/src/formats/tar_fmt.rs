use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use tar::{Archive, Builder, EntryType};

use crate::formats::{
    InputFile, InputItem, Inputs, build_listing_from_volumes, collect_input_items,
    format_unix_timestamp, input_error, make_entry, matches_selection,
};
use crate::model::{
    ArchiveEntry, ArchiveFormat, ArchiveListing, CompressionLevel, OperationSummary, PreviewContent,
    SkippedEntry, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedReader, TrackedWriter};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::volume::{ArchiveSink, MultiVolumeReader, resolve_volume_set};
use crate::zone_mark::ZoneMark;
use crate::RustyRarError;

pub fn list_tar(path: &Path, format: ArchiveFormat) -> Result<ArchiveListing, RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    let entries = match format {
        ArchiveFormat::Tar => read_tar_entries(BufReader::new(MultiVolumeReader::open(&vol_set)?))?,
        ArchiveFormat::TarGz => {
            read_tar_entries(GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?)))?
        }
        ArchiveFormat::TarZst => {
            let dec =
                zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
            read_tar_entries(dec)?
        }
        ArchiveFormat::Gz => {
            let archive_size = vol_set.total_size;
            let inner_name = gzip_inner_name(&vol_set.logical_archive_path);
            let e = make_entry(
                &inner_name,
                false,
                archive_size,
                Some(archive_size),
                None,
                false,
                Some("GZip".to_owned()),
                None,
            )?;
            vec![e]
        }
        _ => return Err(RustyRarError::UnsupportedFormat(path.display().to_string())),
    };

    build_listing_from_volumes(&vol_set, format, entries)
}

fn read_tar_entries<R: Read>(reader: R) -> Result<Vec<ArchiveEntry>, RustyRarError> {
    let mut archive = Archive::new(reader);
    let mut out = Vec::new();

    for entry_res in archive.entries()? {
        let entry = entry_res?;
        let raw_path = entry.path()?.to_string_lossy().into_owned();
        if raw_path.is_empty() || raw_path == "." || raw_path == "./" {
            continue;
        }
        let header = entry.header();
        let kind = header.entry_type();
        let is_dir = kind.is_dir();
        let size = header.size().unwrap_or(0);
        let modified = header.mtime().ok().and_then(format_unix_timestamp);

        let norm = normalize_archive_entry_path(&raw_path)?;
        if norm.is_empty() {
            continue;
        }
        out.push(make_entry(
            &norm,
            is_dir,
            size,
            None,
            modified,
            false,
            Some("TAR".to_owned()),
            None,
        )?);
    }

    Ok(out)
}

pub fn create_tar_or_gz(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    format: ArchiveFormat,
    level: CompressionLevel,
    volume_size: Option<u64>,
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;

    match format {
        ArchiveFormat::Gz => {
            let one_file = || {
                RustyRarError::InvalidInput(
                    "single-stream .gz requires exactly one input file (use .tar.gz for folders or multiple files)"
                        .to_owned(),
                )
            };
            let [src] = inputs else {
                return Err(one_file());
            };
            if fs::metadata(src).map_err(|e| input_error(src, e))?.is_dir() {
                return Err(one_file());
            }
            let mut input = InputFile::open(src)?;
            let total = input.size();
            let name = src.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let mut skipped = Vec::new();
            tracker.set_totals(1, total);
            tracker.set_current_file(&name);

            let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
            let mut encoder = GzEncoder::new(sink, Compression::new(level.gzip_level()));
            let mut reader = TrackedReader::new(BufReader::new(&mut input), tracker, cancel);
            io::copy(&mut reader, &mut encoder)?;
            input.report_changes(&name, &mut skipped)?;
            tracker.inc_files(1);
            let sink = encoder.finish()?;
            let (final_path, volume_count) = sink.commit(cancel, &mut skipped)?;
            tracker.finish();

            let snap = tracker.snapshot();
            Ok(OperationSummary {
                output_path: final_path,
                format,
                files_processed: 1,
                bytes_processed: total,
                elapsed_ms: snap.elapsed_ms,
                average_speed_mb_s: snap.speed_mb_s,
                volume_count,
                skipped,
                unmarked_files: 0,
            })
        }
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            let Inputs { items, total_bytes, mut skipped } =
                collect_input_items(inputs, output_path, volume_size.is_some())?;
            let file_count = items.iter().filter(|i| !i.is_dir).count() as u64;
            tracker.set_totals(file_count, total_bytes);

            let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
            let (final_path, volume_count) = if format == ArchiveFormat::TarGz {
                let encoder = GzEncoder::new(sink, Compression::new(level.gzip_level()));
                let mut builder = Builder::new(encoder);
                write_tar_items(&mut builder, &items, &mut skipped, tracker, cancel)?;
                let encoder = builder.into_inner()?;
                let sink = encoder.finish()?;
                sink.commit(cancel, &mut skipped)?
            } else {
                let mut builder = Builder::new(sink);
                write_tar_items(&mut builder, &items, &mut skipped, tracker, cancel)?;
                let sink = builder.into_inner()?;
                sink.commit(cancel, &mut skipped)?
            };

            tracker.finish();
            let snap = tracker.snapshot();
            Ok(OperationSummary {
                output_path: final_path,
                format,
                files_processed: snap.files_done,
                bytes_processed: snap.bytes_done,
                elapsed_ms: snap.elapsed_ms,
                average_speed_mb_s: snap.speed_mb_s,
                volume_count,
                skipped,
                unmarked_files: 0,
            })
        }
        _ => Err(RustyRarError::UnsupportedFormat(output_path.display().to_string())),
    }
}

pub fn write_tar_items<W: Write>(
    builder: &mut Builder<W>,
    items: &[InputItem],
    skipped: &mut Vec<SkippedEntry>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<(), RustyRarError> {
    for item in items {
        cancel.check()?;
        tracker.set_current_file(&item.archive_path);
        let path = item.disk_path.as_path();
        if item.is_dir {
            builder
                .append_dir(&item.archive_path, path)
                .map_err(|e| input_error(path, e))?;
        } else {
            let mut input = InputFile::open(path)?;
            let mut header = tar::Header::new_gnu();
            header.set_metadata(&input.metadata()?);
            header.set_size(input.size());
            let mut data = TrackedReader::new(&mut input, tracker, cancel);
            builder.append_data(&mut header, &item.archive_path, &mut data)?;
            input.report_changes(&item.archive_path, skipped)?;
            tracker.inc_files(1);
        }
    }
    Ok(())
}

pub fn extract_tar(
    archive_path: &Path,
    dest_dir: &Path,
    format: ArchiveFormat,
    selected: &[String],
    overwrite: bool,
    mark: &ZoneMark,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    let vol_count = vol_set.volume_count();
    fs::create_dir_all(dest_dir)?;

    match format {
        ArchiveFormat::Gz => {
            let out_name = gzip_inner_name(&vol_set.logical_archive_path);
            let target = sanitize_extract_path(dest_dir, &out_name)?;
            if target.exists() && !overwrite {
                return Err(RustyRarError::AlreadyExists(target.display().to_string()));
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            tracker.set_totals(1, vol_set.total_size);
            tracker.set_current_file(&out_name);
            let is_new = !target.exists();
            let mut decoder = GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?));
            let mut out = TrackedWriter::new(BufWriter::new(mark.create_file(&target)?), tracker, cancel);
            let copy_res = io::copy(&mut decoder, &mut out);
            if copy_res.is_err() && cancel.is_cancelled() && is_new {
                let _ = fs::remove_file(&target);
            }
            copy_res?;
            out.flush()?;
            tracker.inc_files(1);
            tracker.finish();
            let snap = tracker.snapshot();
            Ok(OperationSummary {
                output_path: dest_dir.to_path_buf(),
                format,
                files_processed: 1,
                bytes_processed: snap.bytes_done,
                elapsed_ms: snap.elapsed_ms,
                average_speed_mb_s: snap.speed_mb_s,
                volume_count: vol_count,
                skipped: Vec::new(),
                unmarked_files: 0,
            })
        }
        ArchiveFormat::Tar => extract_tar_stream(
            BufReader::new(MultiVolumeReader::open(&vol_set)?),
            dest_dir,
            format,
            vol_count,
            selected,
            overwrite,
            mark,
            tracker,
            cancel,
        ),
        ArchiveFormat::TarGz => extract_tar_stream(
            GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?)),
            dest_dir,
            format,
            vol_count,
            selected,
            overwrite,
            mark,
            tracker,
            cancel,
        ),
        ArchiveFormat::TarZst => {
            let dec =
                zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
            extract_tar_stream(
                dec, dest_dir, format, vol_count, selected, overwrite, mark, tracker, cancel,
            )
        }
        _ => Err(RustyRarError::UnsupportedFormat(
            archive_path.display().to_string(),
        )),
    }
}

fn extract_tar_stream<R: Read>(
    reader: R,
    dest_dir: &Path,
    format: ArchiveFormat,
    volume_count: usize,
    selected: &[String],
    overwrite: bool,
    mark: &ZoneMark,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    let mut archive = Archive::new(reader);
    for entry_res in archive.entries()? {
        cancel.check()?;
        let mut entry = entry_res?;
        let raw_path = entry.path()?.to_string_lossy().into_owned();
        if raw_path.is_empty() || raw_path == "." || raw_path == "./" {
            continue;
        }
        let kind = entry.header().entry_type();

        // Reject symlinks and hardlinks in untrusted archives to prevent Zip-Slip / link attacks.
        if kind == EntryType::Symlink || kind == EntryType::Link {
            if let Ok(Some(link_target)) = entry.link_name() {
                let link_str = link_target.to_string_lossy();
                if sanitize_extract_path(dest_dir, &link_str).is_err() {
                    return Err(RustyRarError::UnsafePath {
                        entry: raw_path,
                        reason: format!("symlink/hardlink target '{link_str}' escapes destination"),
                    });
                }
            }
            continue;
        }

        let norm = normalize_archive_entry_path(&raw_path)?;
        if norm.is_empty() || !matches_selection(&norm, selected) {
            continue;
        }

        let target = sanitize_extract_path(dest_dir, &raw_path)?;
        tracker.set_current_file(&norm);

        if kind.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if target.exists() && !overwrite {
            return Err(RustyRarError::AlreadyExists(target.display().to_string()));
        }
        let is_new = !target.exists();

        let mut writer = TrackedWriter::new(BufWriter::new(mark.create_file(&target)?), tracker, cancel);
        let copy_res = io::copy(&mut entry, &mut writer);
        if copy_res.is_err() && is_new {
            let _ = fs::remove_file(&target);
        }
        copy_res?;
        writer.flush()?;
        tracker.inc_files(1);
    }

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count,
        skipped: Vec::new(),
        unmarked_files: 0,
    })
}

pub fn test_tar(
    archive_path: &Path,
    format: ArchiveFormat,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    match format {
        ArchiveFormat::Gz => {
            let mut dec = GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?));
            let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
            let bytes = io::copy(&mut dec, &mut sink)?;
            tracker.inc_files(1);
            tracker.finish();
            return Ok(TestSummary {
                archive_path: vol_set.first_volume,
                format,
                files_tested: 1,
                bytes_verified: bytes,
                elapsed_ms: tracker.elapsed().as_millis() as u64,
                ok: true,
            });
        }
        ArchiveFormat::Tar => test_tar_stream(
            BufReader::new(MultiVolumeReader::open(&vol_set)?),
            &vol_set.first_volume,
            format,
            tracker,
            cancel,
        ),
        ArchiveFormat::TarGz => test_tar_stream(
            GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?)),
            &vol_set.first_volume,
            format,
            tracker,
            cancel,
        ),
        ArchiveFormat::TarZst => {
            let dec =
                zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
            test_tar_stream(dec, &vol_set.first_volume, format, tracker, cancel)
        }
        _ => Err(RustyRarError::UnsupportedFormat(
            archive_path.display().to_string(),
        )),
    }
}

fn test_tar_stream<R: Read>(
    reader: R,
    archive_path: &Path,
    format: ArchiveFormat,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    let mut archive = Archive::new(reader);
    let mut files = 0u64;
    let mut bytes = 0u64;
    for entry_res in archive.entries()? {
        cancel.check()?;
        let mut entry = entry_res?;
        let raw_path = entry.path()?.to_string_lossy().into_owned();
        if raw_path.is_empty() || raw_path == "." || raw_path == "./" {
            continue;
        }
        let _ = normalize_archive_entry_path(&raw_path)?;
        tracker.set_current_file(&raw_path);
        if !entry.header().entry_type().is_dir() {
            let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
            bytes = bytes.saturating_add(io::copy(&mut entry, &mut sink)?);
            files += 1;
            tracker.inc_files(1);
        }
    }
    tracker.finish();
    Ok(TestSummary {
        archive_path: archive_path.to_path_buf(),
        format,
        files_tested: files,
        bytes_verified: bytes,
        elapsed_ms: tracker.elapsed().as_millis() as u64,
        ok: true,
    })
}

pub fn preview_tar_or_gz(
    archive_path: &Path,
    format: ArchiveFormat,
    entry_path: &str,
) -> Result<PreviewContent, RustyRarError> {
    let max_bytes = max_preview_bytes_for_entry(entry_path);
    let vol_set = resolve_volume_set(archive_path)?;
    match format {
        ArchiveFormat::Gz => {
            let dec = GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?));
            let mut buf = Vec::new();
            dec.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
            let total = buf.len() as u64;
            Ok(build_preview(entry_path, &buf, total))
        }
        ArchiveFormat::Tar => read_tar_entry_preview(
            BufReader::new(MultiVolumeReader::open(&vol_set)?),
            entry_path,
            max_bytes,
        ),
        ArchiveFormat::TarGz => read_tar_entry_preview(
            GzDecoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?)),
            entry_path,
            max_bytes,
        ),
        ArchiveFormat::TarZst => {
            let dec =
                zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
            read_tar_entry_preview(dec, entry_path, max_bytes)
        }
        _ => Err(RustyRarError::UnsupportedFormat(
            archive_path.display().to_string(),
        )),
    }
}

fn read_tar_entry_preview<R: Read>(
    reader: R,
    target_path: &str,
    max_bytes: usize,
) -> Result<PreviewContent, RustyRarError> {
    let target_norm = normalize_archive_entry_path(target_path)?;
    let mut archive = Archive::new(reader);
    for entry_res in archive.entries()? {
        let entry = entry_res?;
        let raw_path = entry.path()?.to_string_lossy().into_owned();
        if let Ok(norm) = normalize_archive_entry_path(&raw_path) {
            if norm == target_norm && !entry.header().entry_type().is_dir() {
                let total = entry.header().size().unwrap_or(0);
                let mut buf = Vec::new();
                entry.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
                return Ok(build_preview(&norm, &buf, total));
            }
        }
    }
    Err(RustyRarError::EntryNotFound(target_path.to_owned()))
}

fn gzip_inner_name(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    if let Some(stripped) = name.strip_suffix(".gz") {
        stripped.to_owned()
    } else {
        format!("{name}.out")
    }
}
