pub mod rar_fmt;
pub mod sevenz_fmt;
pub mod tar_fmt;
pub mod zip_fmt;
mod zip_names;
pub mod zip_utf8;
pub mod zstd_fmt;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;

use crate::progress::CancelToken;
use crate::model::{ArchiveEntry, ArchiveFormat, ArchiveListing, SkippedEntry};
use crate::security::normalize_archive_entry_path;
use crate::volume::{VolumeSet, old_archive};
use crate::RustyRarError;

/// Tracks files created during an extraction so they can be removed if the operation is cancelled.
/// Only files that did not exist before extraction are tracked, so pre-existing files are never deleted.
pub struct PartialFileGuard {
    paths: Vec<PathBuf>,
    cancel: CancelToken,
}

impl PartialFileGuard {
    pub fn new(cancel: CancelToken) -> Self {
        Self {
            paths: Vec::new(),
            cancel,
        }
    }

    pub fn track(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    pub fn disarm(&mut self) {
        self.paths.clear();
    }
}

impl Drop for PartialFileGuard {
    fn drop(&mut self) {
        if self.cancel.is_cancelled() {
            for p in &self.paths {
                let _ = fs::remove_file(p);
            }
        }
    }
}

/// Source item collected from disk for archiving.
#[derive(Debug, Clone)]
pub struct InputItem {
    pub disk_path: PathBuf,
    pub archive_path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// An error about an input, with its name.
pub(crate) fn input_error(path: &Path, error: io::Error) -> io::Error {
    let message = format!("cannot read '{}': {error}", path.display());
    io::Error::new(error.kind(), message)
}

pub(crate) fn not_a_regular_file(path: &Path) -> RustyRarError {
    RustyRarError::InvalidInput(format!("'{}' is not a regular file", path.display()))
}

/// A file that is being packed. Every format reads its input through this.
///
/// It gives as many bytes as the file had when it was opened: a file that has grown is cut there,
/// and one that has become shorter is an error.
pub(crate) struct InputFile {
    data: io::Take<File>,
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
}

impl InputFile {
    pub fn open(path: &Path) -> Result<Self, RustyRarError> {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // Opening a pipe would otherwise wait for a writer.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
        let file = options.open(path).map_err(|e| match fs::metadata(path) {
            // A socket cannot even be opened.
            Ok(meta) if !meta.is_file() => not_a_regular_file(path),
            _ => input_error(path, e).into(),
        })?;
        let meta = file.metadata().map_err(|e| input_error(path, e))?;
        // It may have been replaced since it was found.
        if !meta.is_file() {
            return Err(not_a_regular_file(path));
        }
        Ok(Self {
            data: file.take(meta.len()),
            path: path.to_path_buf(),
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    /// The size when the file was opened.
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn metadata(&self) -> io::Result<fs::Metadata> {
        self.data.get_ref().metadata().map_err(|e| input_error(&self.path, e))
    }

    /// Call after reading. Reports the entry `name` if the file was written to meanwhile.
    pub fn report_changes(
        &self,
        name: &str,
        skipped: &mut Vec<SkippedEntry>,
    ) -> io::Result<()> {
        let meta = self.metadata()?;
        if meta.len() != self.size || meta.modified().ok() != self.modified {
            report(skipped, name, "changed while it was being read");
        }
        Ok(())
    }
}

impl Read for InputFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = match self.data.read(buf) {
            Ok(0) if !buf.is_empty() && self.data.limit() > 0 => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "it became shorter while it was being read",
            )),
            result => result,
        };
        result.map_err(|error| input_error(&self.path, error))
    }
}

pub(crate) fn report(skipped: &mut Vec<SkippedEntry>, path: &str, reason: impl Into<String>) {
    skipped.push(SkippedEntry {
        path: path.to_owned(),
        reason: reason.into(),
    });
}

/// Seconds since 1970. Earlier dates become 1970.
pub(crate) fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The path `relative` with `/` between its parts, and whether its last part had to be altered.
///
/// A backslash separates folders in archives, so one in a name becomes `_`. Parts that are not
/// UTF-8 get the replacement character.
#[cfg(unix)]
fn archive_name(relative: &Path) -> (String, bool) {
    use std::os::unix::ffi::OsStrExt;
    let mut altered = false;
    let parts: Vec<String> = relative
        .components()
        .map(|part| {
            let bytes = part.as_os_str().as_bytes();
            // The root is kept, so that it is rejected.
            let name = match part {
                std::path::Component::RootDir => return String::new(),
                _ => String::from_utf8_lossy(bytes).replace('\\', "_"),
            };
            altered = name.as_bytes() != bytes;
            name
        })
        .collect();
    (parts.join("/"), altered)
}

#[cfg(not(unix))]
fn archive_name(relative: &Path) -> (String, bool) {
    let is_unicode = relative.file_name().is_none_or(|name| name.to_str().is_some());
    (relative.to_string_lossy().replace('\\', "/"), !is_unicode)
}

/// Whether two paths name the same file. A link at the end is not followed.
fn same_path(a: &Path, b: &Path) -> bool {
    let resolve = |path: &Path| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            fs::canonicalize(parent).map(|parent| parent.join(name))
        }
        (Some(_), Some(name)) => fs::canonicalize(".").map(|parent| parent.join(name)),
        _ => fs::canonicalize(path),
    };
    a == b || matches!((resolve(a), resolve(b)), (Ok(a), Ok(b)) if a == b)
}

/// What `collect_input_items` found.
pub struct Inputs {
    pub items: Vec<InputItem>,
    pub total_bytes: u64,
    /// What is left out, or stored under another name.
    pub skipped: Vec<SkippedEntry>,
}

/// The inputs while they are collected.
#[derive(Default)]
struct Collector {
    items: Vec<InputItem>,
    total_bytes: u64,
    skipped: Vec<SkippedEntry>,
    /// The path on the disk of each name in the archive, and whether it is a folder.
    names: HashMap<String, (PathBuf, bool)>,
}

impl Collector {
    /// Add `path`, found at `relative` below the folder of its input.
    fn add(
        &mut self,
        path: &Path,
        relative: &Path,
        meta: &fs::Metadata,
    ) -> Result<(), RustyRarError> {
        let (name, altered) = archive_name(relative);
        let archive_path = normalize_archive_entry_path(&name)?;
        if archive_path.is_empty() {
            return Ok(());
        }
        // What a link leads to is packed in its place, if that is a file.
        let followed;
        let meta = if meta.is_symlink() {
            followed = fs::metadata(path).map_err(|e| input_error(path, e))?;
            if followed.is_dir() {
                return Err(RustyRarError::InvalidInput(format!(
                    "'{}' is a link to a folder, which cannot be packed",
                    path.display()
                )));
            }
            &followed
        } else {
            meta
        };
        if cfg!(unix) && !(meta.is_file() || meta.is_dir()) {
            report(&mut self.skipped, &archive_path, "not a regular file");
            return Ok(());
        }
        if let Some((first, is_dir)) = self.names.get(&archive_path) {
            // Two folders become one, with the details of the first.
            if same_path(first, path) {
                return Ok(());
            }
            if *is_dir && meta.is_dir() {
                if altered {
                    let original = relative.to_string_lossy();
                    report(&mut self.skipped, &original, format!("stored as \"{archive_path}\""));
                }
                return Ok(());
            }
            return Err(RustyRarError::InvalidInput(format!(
                "'{}' and '{}' would both be stored as '{archive_path}'",
                first.display(),
                path.display()
            )));
        }
        self.names.insert(archive_path.clone(), (path.to_path_buf(), meta.is_dir()));
        if altered {
            let original = relative.to_string_lossy();
            report(&mut self.skipped, &original, format!("stored as \"{archive_path}\""));
        }
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.items.push(InputItem {
            disk_path: path.to_path_buf(),
            archive_path,
            is_dir,
            size,
        });
        Ok(())
    }
}

/// Recursively scan input paths with `walkdir` into clean relative archive entries.
///
/// A link to a file is packed as that file. One to a folder is followed only if it is an input itself,
/// and an error inside a folder.
///
/// An older archive at `output_path`, or its volumes with `split`, is skipped when it is inside one
/// of the input folders, so it is not packed into the archive that replaces it.
pub fn collect_input_items(
    inputs: &[PathBuf],
    output_path: &Path,
    split: bool,
) -> Result<Inputs, RustyRarError> {
    if inputs.is_empty() {
        return Err(RustyRarError::InvalidInput(
            "at least one input file or folder is required".to_owned(),
        ));
    }

    let old: HashSet<PathBuf> =
        old_archive(output_path, split)?.iter().filter_map(|p| fs::canonicalize(p).ok()).collect();
    let old_names: HashSet<&OsStr> = old.iter().filter_map(|path| path.file_name()).collect();
    let mut found = Collector::default();

    for raw_input in inputs {
        let meta = fs::metadata(raw_input).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => RustyRarError::InvalidInput(format!(
                "input path does not exist: {}",
                raw_input.display()
            )),
            _ => input_error(raw_input, e).into(),
        })?;

        let base_parent = raw_input.parent().unwrap_or_else(|| Path::new(""));
        if !meta.is_dir() {
            if inputs.len() == 1 && !meta.is_file() {
                return Err(not_a_regular_file(raw_input));
            }
            let file_name = raw_input
                .file_name()
                .ok_or_else(|| RustyRarError::InvalidInput("invalid input filename".to_owned()))?;
            found.add(raw_input, Path::new(file_name), &meta)?;
            continue;
        }

        // Directory: walk recursively including the root folder name.
        for entry_res in WalkDir::new(raw_input).follow_links(false) {
            let entry = entry_res.map_err(|e| RustyRarError::Io(e.into()))?;
            // The name is compared first because resolving the path of every file is slow.
            if old_names.contains(entry.file_name())
                && entry.file_type().is_file()
                && fs::canonicalize(entry.path()).is_ok_and(|p| old.contains(&p))
            {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(base_parent)
                .unwrap_or(entry.path());
            if entry.depth() == 0 {
                found.add(entry.path(), relative, &meta)?;
                continue;
            }
            let meta = entry.metadata().map_err(|e| RustyRarError::Io(e.into()))?;
            found.add(entry.path(), relative, &meta)?;
        }
    }

    if found.items.is_empty() {
        let mut message = "there is nothing to store".to_owned();
        if let Some(first) = found.skipped.first() {
            message += &format!(": '{}' was left out, {}", first.path, first.reason);
            if found.skipped.len() > 1 {
                message += &format!(", and {} more", found.skipped.len() - 1);
            }
        }
        return Err(RustyRarError::InvalidInput(message));
    }

    Ok(Inputs {
        items: found.items,
        total_bytes: found.total_bytes,
        skipped: found.skipped,
    })
}

/// Build an `ArchiveEntry` cleanly from normalized metadata.
pub fn make_entry(
    raw_path: &str,
    is_dir: bool,
    size: u64,
    compressed_size: Option<u64>,
    modified: Option<String>,
    encrypted: bool,
    method: Option<String>,
    crc32: Option<u32>,
) -> Result<ArchiveEntry, RustyRarError> {
    let norm = normalize_archive_entry_path(raw_path)?;
    let (parent, name) = split_parent_name(&norm);
    let ratio = match (is_dir, size, compressed_size) {
        (false, s, Some(c)) if s > 0 => {
            let pct = (1.0 - (c as f64 / s as f64)) * 100.0;
            Some((pct * 10.0).round() / 10.0)
        }
        (false, 0, Some(0)) => Some(0.0),
        _ => None,
    };

    Ok(ArchiveEntry {
        path: norm,
        name,
        parent,
        is_dir,
        size,
        compressed_size,
        ratio,
        modified,
        encrypted,
        method,
        crc32,
    })
}

pub fn split_parent_name(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((parent, name)) => (parent.to_owned(), name.to_owned()),
        None => (String::new(), path.to_owned()),
    }
}

pub fn build_listing(
    archive_path: &Path,
    format: ArchiveFormat,
    entries: Vec<ArchiveEntry>,
) -> Result<ArchiveListing, RustyRarError> {
    let vol_set = crate::volume::resolve_volume_set(archive_path)?;
    build_listing_from_volumes(&vol_set, format, entries)
}

pub fn build_listing_from_volumes(
    vol_set: &VolumeSet,
    format: ArchiveFormat,
    entries: Vec<ArchiveEntry>,
) -> Result<ArchiveListing, RustyRarError> {
    let archive_size = vol_set.total_size;
    let volume_count = vol_set.volume_count();
    let mut total_uncompressed = 0u64;
    let mut total_compressed = 0u64;
    let mut folder_count = 0usize;
    let mut has_encrypted_entries = false;

    for e in &entries {
        if e.is_dir {
            folder_count += 1;
        } else {
            total_uncompressed = total_uncompressed.saturating_add(e.size);
            total_compressed = total_compressed.saturating_add(e.compressed_size.unwrap_or(0));
        }
        if e.encrypted {
            has_encrypted_entries = true;
        }
    }

    if total_compressed == 0 && !entries.is_empty() {
        total_compressed = archive_size;
    }

    let entry_count = entries.len().saturating_sub(folder_count);
    let format_label = if volume_count > 1 {
        format!("{} • {} vol", format.label(), volume_count)
    } else {
        format.label().to_owned()
    };

    Ok(ArchiveListing {
        archive_path: vol_set.first_volume.clone(),
        format,
        format_label,
        archive_size,
        volume_count,
        total_uncompressed,
        total_compressed,
        entry_count,
        folder_count,
        has_encrypted_entries,
        name_encoding: None,
        entries,
    })
}

/// Check if an entry path matches any selected entry or folder prefix.
pub fn matches_selection(entry_path: &str, selected: &[String]) -> bool {
    if selected.is_empty() {
        return true;
    }
    selected.iter().any(|sel| {
        let sel_trim = sel.trim_end_matches('/');
        entry_path == sel_trim || entry_path.starts_with(&format!("{sel_trim}/"))
    })
}

pub fn format_unix_timestamp(secs: u64) -> Option<String> {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 7Z counts time in steps of 100 ns since 1601.
pub(crate) fn from_windows_time(ticks: u64) -> Option<SystemTime> {
    const UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    let since_1601 = Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100);
    SystemTime::UNIX_EPOCH
        .checked_sub(Duration::from_secs(UNIX_EPOCH_SECS))?
        .checked_add(since_1601)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;

    /// An opened file with 100 bytes, and its path to write to.
    fn input() -> (tempfile::TempDir, PathBuf, InputFile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, [1; 100]).unwrap();
        let input = InputFile::open(&path).unwrap();
        (dir, path, input)
    }

    fn read(input: &mut InputFile) -> (io::Result<usize>, Vec<SkippedEntry>) {
        let result = input.read_to_end(&mut Vec::new());
        let mut skipped = Vec::new();
        input.report_changes("a", &mut skipped).unwrap();
        (result, skipped)
    }

    #[test]
    fn a_shorter_input_is_an_error() {
        let (_dir, path, mut input) = input();
        fs::write(&path, [1; 10]).unwrap();
        let error = read(&mut input).0.unwrap_err();
        assert!(error.to_string().contains("became shorter"), "{error}");
    }

    #[test]
    fn a_longer_input_is_cut_and_reported() {
        let (_dir, path, mut input) = input();
        File::options().append(true).open(path).unwrap().write_all(b"more").unwrap();
        let (result, skipped) = read(&mut input);
        assert_eq!(result.unwrap(), 100);
        assert_eq!(skipped[0].reason, "changed while it was being read");
    }

    #[test]
    fn an_unchanged_input_is_not_reported() {
        let (_dir, _path, mut input) = input();
        let (result, skipped) = read(&mut input);
        assert_eq!(result.unwrap(), 100);
        assert!(skipped.is_empty());
    }

    /// Not every file system takes such names, so this is tested without one.
    #[test]
    fn names_are_made_fit_for_an_archive() {
        let name = |bytes| archive_name(Path::new(OsStr::from_bytes(bytes)));
        assert_eq!(name(b"a/b"), ("a/b".to_owned(), false));
        assert_eq!(name(b"a/b\\c"), ("a/b_c".to_owned(), true));
        assert_eq!(name(b"a/\xffb"), ("a/\u{fffd}b".to_owned(), true));
        // Only the altered part itself counts, not what is in an altered folder.
        assert_eq!(name(b"a\\b/c"), ("a_b/c".to_owned(), false));
    }
}
