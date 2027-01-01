use std::ffi::CString;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use unrar::Archive;
use unrar_sys as sys;

use crate::formats::{build_listing_from_volumes, make_entry, matches_selection};
use crate::model::{ArchiveFormat, ArchiveListing, OperationSummary, PreviewContent, TestSummary};
use crate::preview::build_preview;
use crate::progress::{CancelToken, ProgressTracker};
use crate::security::{normalize_archive_entry_path, sanitize_extract_path};
use crate::volume::{MultiVolumeReader, VolumeKind, VolumeSet, resolve_volume_set};
use crate::zone_mark::ZoneMark;
use crate::RustyRarError;

// UnRAR calls functions of this library, but `unrar_sys` does not name it. A program that gets it from
// nowhere else, such as the tests of this crate, could not be linked.
#[cfg(windows)]
#[link(name = "advapi32")]
unsafe extern "system" {}

/// Prepare a filesystem path that UnRAR's native C engine can open directly.
///
/// - For single `.rar` or native multi-volume RAR sets (`.part1.rar`, `.part2.rar`, ... or `.rar` + `.r00`),
///   returns the resolved `first_volume` directly so UnRAR steps across all volumes automatically.
/// - For byte-split `.rar.001`, `.rar.002`, ... sets, reassembles the stream into a temporary `.rar`
///   file kept alive for the duration of the operation.
fn prepare_rar_source(
    path: &Path,
) -> Result<(VolumeSet, PathBuf, Option<PathBuf>), RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    if vol_set.kind == VolumeKind::NumberedSplit && vol_set.volumes.len() > 1 {
        let mut reader = MultiVolumeReader::open(&vol_set)?;
        let tmp_path = std::env::temp_dir().join(format!(
            "rustyrar-joined-{}-{}.rar",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut out = BufWriter::with_capacity(1024 * 1024, File::create(&tmp_path)?);
        if let Err(e) = io::copy(&mut reader, &mut out).and_then(|_| out.flush()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(RustyRarError::Io(e));
        }
        return Ok((vol_set, tmp_path.clone(), Some(tmp_path)));
    }
    let first = vol_set.first_volume.clone();
    Ok((vol_set, first, None))
}

struct TempCleanup(Option<PathBuf>);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn list_rar(path: &Path, password: Option<&str>) -> Result<ArchiveListing, RustyRarError> {
    let (vol_set, effective_path, tmp) = prepare_rar_source(path)?;
    let _cleanup = TempCleanup(tmp);
    let open = match password {
        Some(pw) => Archive::with_password(&effective_path, pw).open_for_listing(),
        None => Archive::new(&effective_path).open_for_listing(),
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

    build_listing_from_volumes(&vol_set, ArchiveFormat::Rar, entries)
}

/// Header fields of one RAR entry, copied out of the C header struct.
struct RarEntryMeta {
    raw_name: String,
    is_dir: bool,
    unpacked_size: u64,
}

/// State that the UnRAR data callback fills while one entry is unpacked.
struct StreamSink<'a> {
    tracker: &'a ProgressTracker,
    cancel: &'a CancelToken,
    writer: Option<BufWriter<File>>,
    written: u64,
    failed: Option<String>,
}

/// Called by UnRAR for every block of unpacked data. Returning -1 stops the operation.
extern "C" fn stream_callback(
    msg: sys::UINT,
    user: sys::LPARAM,
    p1: sys::LPARAM,
    p2: sys::LPARAM,
) -> c_int {
    if user == 0 {
        return 0;
    }
    // SAFETY: `user` is the live `StreamSink` passed to `process_entry`, and UnRAR calls this
    // callback on the same thread while that borrow is active.
    let sink = unsafe { &mut *(user as *mut StreamSink<'_>) };
    if sink.cancel.is_cancelled() {
        return -1;
    }
    if msg == sys::UCM_CHANGEVOLUME || msg == sys::UCM_CHANGEVOLUMEW {
        // Stop promptly if the next volume is missing (`RAR_VOL_ASK`), otherwise allow switch.
        return if p2 == sys::RAR_VOL_ASK { -1 } else { 0 };
    }
    if msg != sys::UCM_PROCESSDATA {
        return 0;
    }
    let data = unsafe { std::slice::from_raw_parts(p1 as *const u8, p2 as usize) };
    if let Some(out) = sink.writer.as_mut() {
        if let Err(err) = out.write_all(data) {
            sink.failed = Some(err.to_string());
            return -1;
        }
    }
    sink.written += data.len() as u64;
    sink.tracker.inc_bytes(data.len() as u64);
    0
}

/// Unpacks the entry that the last header call selected, and streams the data to the sink.
/// Test mode verifies the CRC and hands every block to the callback, so no buffer is built.
fn process_entry(handle: *const sys::Handle, sink: &mut StreamSink<'_>) -> Result<(), RustyRarError> {
    let user = sink as *mut StreamSink<'_> as sys::LPARAM;
    let code = unsafe {
        sys::RARSetCallback(handle, Some(stream_callback), user);
        #[cfg(windows)]
        {
            sys::RARProcessFileW(handle, sys::RAR_TEST, std::ptr::null(), std::ptr::null())
        }
        #[cfg(not(windows))]
        {
            sys::RARProcessFile(handle, sys::RAR_TEST, std::ptr::null(), std::ptr::null())
        }
    };
    if let Some(err) = sink.failed.take() {
        return Err(RustyRarError::Io(std::io::Error::other(err)));
    }
    if sink.cancel.is_cancelled() {
        return Err(RustyRarError::Cancelled);
    }
    if code != sys::ERAR_SUCCESS {
        return Err(map_code(code));
    }
    Ok(())
}

/// Steps over the current entry without unpacking it.
fn skip_entry(handle: *const sys::Handle) -> Result<(), RustyRarError> {
    let code = unsafe {
        #[cfg(windows)]
        {
            sys::RARProcessFileW(handle, sys::RAR_SKIP, std::ptr::null(), std::ptr::null())
        }
        #[cfg(not(windows))]
        {
            sys::RARProcessFile(handle, sys::RAR_SKIP, std::ptr::null(), std::ptr::null())
        }
    };
    if code != sys::ERAR_SUCCESS {
        return Err(map_code(code));
    }
    Ok(())
}

/// Closes the archive handle when it goes out of scope, also on an early return.
struct RarHandle(*const sys::Handle);

impl Drop for RarHandle {
    fn drop(&mut self) {
        unsafe {
            sys::RARCloseArchive(self.0);
        }
    }
}

/// Opens the archive and calls `on_entry` for each header, in archive order.
fn walk_rar_archive(
    archive_path: &Path,
    password: Option<&str>,
    mut on_entry: impl FnMut(*const sys::Handle, &RarEntryMeta) -> Result<(), RustyRarError>,
) -> Result<(), RustyRarError> {
    #[cfg(windows)]
    let wide: Vec<u16> = archive_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    #[cfg(not(windows))]
    let c_path = CString::new(archive_path.to_string_lossy().as_bytes())
        .map_err(|_| RustyRarError::InvalidInput("archive path has a null byte".to_owned()))?;

    let mut open: sys::OpenArchiveDataEx = unsafe { std::mem::zeroed() };
    open.open_mode = sys::RAR_OM_EXTRACT;
    #[cfg(windows)]
    {
        open.archive_name_w = wide.as_ptr();
        open.archive_name = std::ptr::null();
    }
    #[cfg(not(windows))]
    {
        open.archive_name = c_path.as_ptr();
        open.archive_name_w = std::ptr::null();
    }

    let raw = unsafe { sys::RAROpenArchiveEx(&open) };
    if open.open_result != sys::ERAR_SUCCESS as u32 {
        return Err(map_code(open.open_result as c_int));
    }
    if raw.is_null() {
        return Err(RustyRarError::Rar("could not open the archive".to_owned()));
    }
    let handle = RarHandle(raw);

    let password = password.map(|pw| CString::new(pw).unwrap_or_default());
    if let Some(pw) = password.as_ref() {
        unsafe {
            sys::RARSetPassword(handle.0, pw.as_ptr());
        }
    }

    loop {
        let mut header: sys::HeaderDataEx = unsafe { std::mem::zeroed() };
        let code = unsafe { sys::RARReadHeaderEx(handle.0, &mut header) };
        if code == sys::ERAR_END_ARCHIVE {
            break;
        }
        if code != sys::ERAR_SUCCESS {
            return Err(map_code(code));
        }
        let meta = RarEntryMeta {
            raw_name: header_name(&header),
            is_dir: header.flags & sys::RHDF_DIRECTORY != 0,
            unpacked_size: header.unp_size as u64 | ((header.unp_size_high as u64) << 32),
        };
        on_entry(handle.0, &meta)?;
    }
    Ok(())
}

/// Entry name from the header. Windows keeps the wide field, other systems the narrow one.
fn header_name(header: &sys::HeaderDataEx) -> String {
    #[cfg(windows)]
    {
        let raw: Vec<u16> = header
            .filename_w
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u16)
            .collect();
        String::from_utf16_lossy(&raw)
    }
    #[cfg(not(windows))]
    {
        let bytes: Vec<u8> = header
            .filename
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

pub fn extract_rar(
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
    let (vol_set, effective_path, tmp) = prepare_rar_source(archive_path)?;
    let _cleanup = TempCleanup(tmp);
    fs::create_dir_all(dest_dir)?;

    // Header-only pass for the totals. It reads no file data, so it is cheap.
    if let Ok(listing) = list_rar(&effective_path, password) {
        tracker.set_totals(listing.entry_count as u64, listing.total_uncompressed);
    }

    // Cache of directories already created, so we do not call create_dir_all
    // (a stat + syscall) for every file that shares a parent folder.
    let mut created_dirs: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();
    created_dirs.insert(dest_dir.to_path_buf());

    let mut partial_paths: Vec<std::path::PathBuf> = Vec::new();

    let walk_result = walk_rar_archive(&effective_path, password, |handle, meta| {
        cancel.check()?;
        let norm = normalize_archive_entry_path(&meta.raw_name)?;
        if norm.is_empty() || !matches_selection(&norm, selected) {
            return skip_entry(handle);
        }

        let target = sanitize_extract_path(dest_dir, &meta.raw_name)?;
        tracker.set_current_file(&norm);
        if meta.is_dir {
            if created_dirs.insert(target.clone()) {
                fs::create_dir_all(&target)?;
            }
            return skip_entry(handle);
        }
        if let Some(parent) = target.parent() {
            if created_dirs.insert(parent.to_path_buf()) {
                fs::create_dir_all(parent)?;
            }
        }
        if target.exists() && !overwrite {
            return Err(RustyRarError::AlreadyExists(target.display().to_string()));
        }
        let is_new = !target.exists();
        if is_new {
            partial_paths.push(target.clone());
        }

        let file = mark.create_file(&target)?;
        let mut sink = StreamSink {
            tracker,
            cancel,
            // A small entry needs only a small buffer, so an archive with many files
            // does not allocate a 1 MB buffer for every one of them.
            writer: Some(BufWriter::with_capacity(
                meta.unpacked_size.clamp(64 * 1024, 1024 * 1024) as usize,
                file,
            )),
            written: 0,
            failed: None,
        };
        let result = process_entry(handle, &mut sink);
        if let Some(out) = sink.writer.as_mut() {
            out.flush()?;
        }
        result?;
        if sink.written < meta.unpacked_size {
            tracker.inc_bytes(meta.unpacked_size - sink.written);
        }
        tracker.inc_files(1);
        Ok(())
    });

    if let Err(_) = &walk_result {
        for p in &partial_paths {
            let _ = fs::remove_file(p);
        }
    }
    walk_result?;

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::Rar,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count: vol_set.volume_count(),
        skipped: Vec::new(),
        unmarked_files: 0,
    })
}

pub fn test_rar(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let (vol_set, effective_path, tmp) = prepare_rar_source(archive_path)?;
    let _cleanup = TempCleanup(tmp);

    // Header-only pass, so the bar has a total to work with.
    if let Ok(listing) = list_rar(&effective_path, password) {
        tracker.set_totals(listing.entry_count as u64, listing.total_uncompressed);
    }

    let mut tested = 0u64;
    let mut bytes = 0u64;

    walk_rar_archive(&effective_path, password, |handle, meta| {
        cancel.check()?;
        let norm = normalize_archive_entry_path(&meta.raw_name)?;
        tracker.set_current_file(&norm);
        if meta.is_dir {
            return skip_entry(handle);
        }
        let mut sink = StreamSink {
            tracker,
            cancel,
            writer: None,
            written: 0,
            failed: None,
        };
        process_entry(handle, &mut sink)?;
        bytes = bytes.saturating_add(sink.written);
        tested += 1;
        tracker.inc_files(1);
        Ok(())
    })?;

    tracker.finish();
    Ok(TestSummary {
        archive_path: vol_set.first_volume,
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
    let (_vol_set, effective_path, tmp) = prepare_rar_source(archive_path)?;
    let _cleanup = TempCleanup(tmp);
    let mut cursor = match password {
        Some(pw) => Archive::with_password(&effective_path, pw).open_for_processing(),
        None => Archive::new(&effective_path).open_for_processing(),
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

/// Turns an UnRAR result code into our error type.
fn map_code(code: c_int) -> RustyRarError {
    match code {
        sys::ERAR_MISSING_PASSWORD => RustyRarError::PasswordRequired,
        sys::ERAR_BAD_PASSWORD => RustyRarError::InvalidPassword,
        sys::ERAR_BAD_DATA => {
            RustyRarError::Rar("RAR data is damaged, or the password is wrong".to_owned())
        }
        sys::ERAR_BAD_ARCHIVE => RustyRarError::Rar("not a valid RAR archive".to_owned()),
        sys::ERAR_EOPEN => RustyRarError::Rar("cannot open the archive file".to_owned()),
        sys::ERAR_ECREATE => RustyRarError::Rar("cannot create the output file".to_owned()),
        sys::ERAR_EWRITE => RustyRarError::Rar("cannot write the output file".to_owned()),
        other => RustyRarError::Rar(format!("UnRAR error code {other}")),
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
    use super::format_dos_time;

    #[test]
    fn dos_time_is_decoded() {
        let dos = (46 << 25) | (12 << 21) | (23 << 16) | (14 << 11) | (45 << 5) | 15;
        assert_eq!(format_dos_time(dos).as_deref(), Some("2026-12-23 14:45:30"));
        assert_eq!(format_dos_time(0), None);
    }
}
