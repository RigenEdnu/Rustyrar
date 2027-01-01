use rayon::prelude::*;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::formats::zip_names::{EntryNames, decode_entry_names, is_dir_name};
use crate::formats::{
    InputFile, InputItem, Inputs, build_listing_from_volumes, collect_input_items,
    make_entry, matches_selection,
};
use crate::model::{
    ArchiveFormat, ArchiveListing, CompressionLevel, NameEncoding, OperationSummary, PreviewContent,
    SkippedEntry, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedWriter};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::volume::{ArchiveSink, MultiVolumeReader, resolve_volume_set};
use crate::zone_mark::ZoneMark;
use crate::{RustyRarError, THREAD_NAME};

pub fn list_zip(
    path: &Path,
    password: Option<&str>,
    encoding: NameEncoding,
) -> Result<ArchiveListing, RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    let reader = BufReader::new(MultiVolumeReader::open(&vol_set)?);
    let mut archive = ZipArchive::new(reader)?;
    let EntryNames { names, encoding } = decode_entry_names(&archive, encoding)?;
    let mut entries = Vec::with_capacity(archive.len());

    for (i, name) in names.iter().enumerate() {
        let mut need_decrypt = false;
        let mut meta = match archive.by_index(i) {
            Ok(entry) => Some((
                name.clone(),
                is_dir_name(name),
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
                    name.clone(),
                    is_dir_name(name),
                    entry.size(),
                    Some(entry.compressed_size()),
                    format_zip_time(entry.last_modified()),
                    true,
                    Some(format!("{:?}", entry.compression())),
                    Some(entry.crc32()),
                ));
            } else {
                // The central directory still holds the real size and method for an
                // encrypted entry, even without the password. Read them from there so
                // the list and the free-space check show the true size.
                let (raw_name, is_dir, size, compressed_size, modified, method, crc32) =
                    match archive.by_index_data(i) {
                        Ok(e) => (
                            name.clone(),
                            is_dir_name(name),
                            e.size(),
                            Some(e.compressed_size()),
                            format_zip_time(e.last_modified()),
                            Some(format!("{:?}", e.compression())),
                            Some(e.crc32()),
                        ),
                        Err(_) => (
                            name.clone(),
                            is_dir_name(name),
                            0,
                            None,
                            None,
                            Some("Encrypted".to_owned()),
                            None,
                        ),
                    };
                if let Ok(norm) = normalize_archive_entry_path(&raw_name) {
                    if !norm.is_empty() {
                        entries.push(make_entry(
                            &norm,
                            is_dir,
                            size,
                            compressed_size,
                            modified,
                            true,
                            method,
                            crc32,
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

    let mut listing = build_listing_from_volumes(&vol_set, ArchiveFormat::Zip, entries)?;
    listing.name_encoding = encoding;
    Ok(listing)
}

/// Create a `.zip` (or split `.zip.001`..) archive with Rayon parallel file loading + optional AES-256 encryption.
/// The first symbolic link in the archive. Its content is only the path that it leads to.
pub(crate) fn first_link(path: &Path) -> Result<Option<String>, RustyRarError> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let names = decode_entry_names(&archive, NameEncoding::Auto)?.names;
    for (i, name) in names.into_iter().enumerate() {
        let entry = archive.by_index_raw(i)?;
        if entry.unix_mode().is_some_and(|mode| mode & 0o170_000 == 0o120_000) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

pub fn create_zip(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    level: CompressionLevel,
    password: Option<&str>,
    threads: usize,
    volume_size: Option<u64>,
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;

    let Inputs { items, total_bytes, mut skipped } = collect_input_items(inputs, output_path, volume_size.is_some())?;
    let file_count = items.iter().filter(|i| !i.is_dir).count() as u64;
    tracker.set_totals(file_count, total_bytes);

    let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
    let mut writer = ZipWriter::new(sink);
    write_items(&mut writer, &items, level, password, threads, tracker, cancel, &mut skipped)?;

    let sink = writer.finish()?;
    let (final_path, volume_count) = sink.commit(cancel, &mut skipped)?;
    tracker.finish();
    let snap = tracker.snapshot();

    Ok(OperationSummary {
        output_path: final_path,
        format: ArchiveFormat::Zip,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count,
        skipped,
        unmarked_files: 0,
    })
}

/// Compress the items and write their entries.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_items(
    writer: &mut ZipWriter<ArchiveSink>,
    items: &[InputItem],
    level: CompressionLevel,
    password: Option<&str>,
    threads: usize,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
    skipped: &mut Vec<SkippedEntry>,
) -> Result<(), RustyRarError> {
    let pool = build_rayon_pool(threads)?;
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

    // The small files are read by several threads, a batch at a time.
    let mut batch = Vec::new().into_iter();
    for (index, item) in items.iter().enumerate() {
        let read = match batch.next() {
            Some(read) => read,
            None => {
                let rest = &items[index..];
                let now = &rest[..batch_len(rest)];
                batch = pool.install(|| read_small_files(now, MAX_IN_MEMORY, cancel))?.into_iter();
                batch.next().flatten()
            }
        };
        cancel.check()?;
        tracker.set_current_file(&item.archive_path);
        if item.is_dir {
            writer.add_directory(&item.archive_path, SimpleFileOptions::default())?;
            continue;
        }
        if let Some(SmallFile { data, changed }) = read {
            writer.start_file(&item.archive_path, file_options)?;
            let mut tw = TrackedWriter::new(&mut *writer, tracker, cancel);
            tw.write_all(&data)?;
            skipped.extend(changed);
        } else {
            let mut input = InputFile::open(&item.disk_path)?;
            let options = file_options.large_file(input.size() > u32::MAX.into());
            writer.start_file(&item.archive_path, options)?;
            let mut tw = TrackedWriter::new(&mut *writer, tracker, cancel);
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                tw.write_all(&buf[..n])?;
            }
            input.report_changes(&item.archive_path, skipped)?;
        }
        tracker.inc_files(1);
    }
    Ok(())
}

/// A file up to this size is read before it is written, so that several can be read at once.
const SMALL_FILE: u64 = 16 << 20;
/// How much content of small files is in memory at the same time.
const MAX_IN_MEMORY: u64 = 128 << 20;

/// A file that was read completely.
struct SmallFile {
    data: Vec<u8>,
    /// The report if it was written to meanwhile.
    changed: Vec<SkippedEntry>,
}

/// How many of these items are a batch: as many as fit in memory by their size, and at least one.
fn batch_len(items: &[InputItem]) -> usize {
    let mut size = 0;
    let fits = |item: &&InputItem| {
        if item.size <= SMALL_FILE {
            size += item.size;
        }
        size <= MAX_IN_MEMORY
    };
    items.iter().take_while(fits).count()
}

/// Read the small files of a batch. `None` for everything else, and for a file that has grown so much
/// since it was found that more than `limit` bytes would be in memory. Those are read while the
/// archive is written.
fn read_small_files(
    batch: &[InputItem],
    limit: u64,
    cancel: &CancelToken,
) -> Result<Vec<Option<SmallFile>>, RustyRarError> {
    let used = AtomicU64::new(0);
    let read = |item: &InputItem| {
        cancel.check()?;
        if item.is_dir || item.size > SMALL_FILE {
            return Ok(None);
        }
        let mut input = InputFile::open(&item.disk_path)?;
        let size = input.size();
        if size > SMALL_FILE || used.fetch_add(size, Ordering::Relaxed) + size > limit {
            return Ok(None);
        }
        let mut data = Vec::with_capacity(size as usize);
        input.read_to_end(&mut data)?;
        let mut changed = Vec::new();
        input.report_changes(&item.archive_path, &mut changed)?;
        Ok(Some(SmallFile { data, changed }))
    };
    batch.par_iter().map(read).collect()
}

/// Extract a `.zip` (or split `.zip.001`..) archive in parallel using Rayon worker-local `ZipArchive` handles,
/// enforcing Zip-Slip protection on every entry.
pub fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
    selected: &[String],
    overwrite: bool,
    encoding: NameEncoding,
    mark: &ZoneMark,
    threads: usize,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    fs::create_dir_all(dest_dir)?;

    let mut partial_guard = super::PartialFileGuard::new(cancel.clone());

    let mut index_archive = ZipArchive::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
    let names = decode_entry_names(&index_archive, encoding)?.names;
    let mut file_indices: Vec<usize> = Vec::new();
    let mut total_bytes = 0u64;
    let mut targets: HashSet<String> = HashSet::new();

    for (i, raw_name) in names.iter().enumerate() {
        cancel.check()?;
        let mut need_decrypt = false;
        let basic = match index_archive.by_index(i) {
            Ok(e) => Some(e.size()),
            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                need_decrypt = true;
                None
            }
            Err(e) => return Err(e.into()),
        };

        let size = if need_decrypt {
            let pw = password.ok_or(RustyRarError::PasswordRequired)?;
            let e = index_archive
                .by_index_decrypt(i, pw.as_bytes())
                .map_err(map_zip_decrypt_error)?;
            e.size()
        } else {
            basic.ok_or_else(|| RustyRarError::InvalidInput("missing zip entry metadata".to_owned()))?
        };

        let is_dir = is_dir_name(raw_name);
        let norm = normalize_archive_entry_path(raw_name)?;
        if norm.is_empty() || !matches_selection(&norm, selected) {
            continue;
        }
        let target = sanitize_extract_path(dest_dir, raw_name)?;
        if is_dir {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.exists() && !overwrite {
                return Err(RustyRarError::AlreadyExists(target.display().to_string()));
            }
            // Some encodings have two codes for one character, so different entries can get the
            // same name. One of them would be lost.
            if let Some(name) = targets.replace(norm) {
                return Err(RustyRarError::InvalidInput(format!(
                    "two files in the archive have the name '{name}' with this name encoding"
                )));
            }
            if !target.exists() {
                partial_guard.track(target.clone());
            }
            total_bytes = total_bytes.saturating_add(size);
            file_indices.push(i);
        }
    }

    tracker.set_totals(file_indices.len() as u64, total_bytes);

    let pool = build_rayon_pool(threads)?;
    let pw_owned = password.map(str::to_owned);
    let volume_paths = vol_set.volumes.clone();

    pool.install(|| {
        // One archive handle and one copy buffer per worker thread, made on first use. Opening an
        // archive re-reads its index, so we must not open one for every few files.
        file_indices
            .par_iter()
            .map_init(
                || None::<(ZipArchive<BufReader<MultiVolumeReader>>, Vec<u8>)>,
                |worker, &idx| -> Result<(), RustyRarError> {
                    if worker.is_none() {
                        let archive = ZipArchive::new(BufReader::with_capacity(
                            1024 * 1024,
                            MultiVolumeReader::from_paths(&volume_paths)?,
                        ))?;
                        *worker = Some((archive, vec![0u8; 1024 * 1024]));
                    }
                    let (local_archive, copy_buf) = worker.as_mut().expect("worker state");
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

                    let raw_name = &names[idx];
                    let target = sanitize_extract_path(dest_dir, raw_name)?;
                    tracker.set_current_file(raw_name);
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mut writer = TrackedWriter::new(
                        BufWriter::with_capacity(1024 * 1024, mark.create_file(&target)?),
                        tracker,
                        cancel,
                    );
                    loop {
                        let n = entry.read(&mut copy_buf[..])?;
                        if n == 0 {
                            break;
                        }
                        writer.write_all(&copy_buf[..n])?;
                    }
                    writer.flush()?;
                    tracker.inc_files(1);
                    Ok(())
                },
            )
            .try_for_each(|result| result)
    })?;

    partial_guard.disarm();
    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::Zip,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count: vol_set.volume_count(),
        skipped: Vec::new(),
        unmarked_files: 0,
    })
}

pub fn test_zip(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
    let names = decode_entry_names(&archive, NameEncoding::Auto)?.names;
    let total_files = archive.len() as u64;
    tracker.set_totals(total_files, 0);
    let mut tested = 0u64;
    let mut bytes = 0u64;

    for (i, raw_name) in names.iter().enumerate() {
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
        let _ = normalize_archive_entry_path(raw_name)?;
        tracker.set_current_file(raw_name);
        if !is_dir_name(raw_name) {
            let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
            bytes = bytes.saturating_add(io::copy(&mut entry, &mut sink)?);
            tested += 1;
            tracker.inc_files(1);
        }
    }

    tracker.finish();
    Ok(TestSummary {
        archive_path: vol_set.first_volume,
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
    encoding: NameEncoding,
) -> Result<PreviewContent, RustyRarError> {
    let target_norm = normalize_archive_entry_path(entry_path)?;
    let max_bytes = max_preview_bytes_for_entry(&target_norm);
    let vol_set = resolve_volume_set(archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;

    let names = decode_entry_names(&archive, encoding)?.names;

    for (i, name) in names.iter().enumerate() {
        if !normalize_archive_entry_path(name).is_ok_and(|norm| norm == target_norm) {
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

        if is_dir_name(name) {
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
    // All threads of this crate have the same name.
    let mut builder = rayon::ThreadPoolBuilder::new().thread_name(|_| THREAD_NAME.to_owned());
    if threads > 0 {
        builder = builder.num_threads(threads);
    }
    builder
        .build()
        .map_err(|e| RustyRarError::Other(format!("failed to initialize worker pool: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(folder: &Path, name: &str, size: u64) -> InputItem {
        InputItem {
            disk_path: folder.join(name),
            archive_path: name.to_owned(),
            is_dir: false,
            size,
        }
    }

    #[test]
    fn a_batch_has_what_fits_in_memory() {
        let items = |sizes: &[u64]| -> Vec<InputItem> {
            sizes.iter().map(|size| item(Path::new("d"), "a", *size)).collect()
        };
        let count = |sizes: &[u64]| batch_len(&items(sizes));
        assert_eq!(count(&[0; 1000]), 1000);
        assert_eq!(count(&[SMALL_FILE; 20]), (MAX_IN_MEMORY / SMALL_FILE) as usize);
        // Large files are not read before they are written.
        assert_eq!(count(&[u64::MAX, 1, SMALL_FILE + 1]), 3);
        let mut many = vec![SMALL_FILE; 8];
        many.push(1);
        assert_eq!(count(&many), 8);
    }

    /// Files that have grown since they were found do not take more memory.
    #[test]
    fn files_that_have_grown_are_read_later() {
        let tmp = tempfile::tempdir().unwrap();
        let batch: Vec<InputItem> = (0..10).map(|i| item(tmp.path(), &i.to_string(), 1)).collect();
        for item in &batch {
            std::fs::write(&item.disk_path, [7; 1000]).unwrap();
        }
        let read = read_small_files(&batch, 4500, &CancelToken::new()).unwrap();
        assert_eq!(read.iter().flatten().map(|file| file.data.len()).sum::<usize>(), 4000);
        assert_eq!(read.len(), 10);
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(read_small_files(&batch, 4500, &cancel), Err(RustyRarError::Cancelled)));
    }
}
