pub mod rar_fmt;
pub mod sevenz_fmt;
pub mod tar_fmt;
pub mod zip_fmt;
pub mod zstd_fmt;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::model::{ArchiveEntry, ArchiveListing, ArchiveFormat};
use crate::security::normalize_archive_entry_path;
use crate::RustyRarError;

/// Source item collected from disk for archiving.
#[derive(Debug, Clone)]
pub struct InputItem {
    pub disk_path: PathBuf,
    pub archive_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mode: Option<u32>,
    pub symlink_target: Option<String>,
}

/// Recursively scan input paths with `walkdir` into clean relative archive entries.
pub fn collect_input_items(inputs: &[PathBuf]) -> Result<(Vec<InputItem>, u64), RustyRarError> {
    if inputs.is_empty() {
        return Err(RustyRarError::InvalidInput(
            "at least one input file or folder is required".to_owned(),
        ));
    }

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut total_bytes = 0u64;

    for raw_input in inputs {
        if !raw_input.exists() {
            return Err(RustyRarError::InvalidInput(format!(
                "input path does not exist: {}",
                raw_input.display()
            )));
        }

        let base_parent = raw_input.parent().unwrap_or_else(|| Path::new(""));
        if raw_input.is_file() {
            let file_name = raw_input
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| RustyRarError::InvalidInput("invalid input filename".to_owned()))?;
            let archive_path = normalize_archive_entry_path(file_name)?;
            if seen.insert(archive_path.clone()) {
                let meta = fs::metadata(raw_input)?;
                let size = meta.len();
                total_bytes = total_bytes.saturating_add(size);
                items.push(InputItem {
                    disk_path: raw_input.clone(),
                    archive_path,
                    is_dir: false,
                    size,
                    mode: item_mode(&meta),
                    symlink_target: None,
                });
            }
            continue;
        }

        // Directory: walk recursively including the root folder name.
        // If `raw_input` is a symlink to a directory on Unix, follow depth 0 by walking its resolved children too.
        let mut walker_roots: Vec<(PathBuf, PathBuf, usize)> = vec![(raw_input.clone(), base_parent.to_path_buf(), 0)];
        #[cfg(unix)]
        if fs::symlink_metadata(raw_input)?.file_type().is_symlink() && raw_input.is_dir() {
            let root_name = raw_input
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| RustyRarError::InvalidInput("invalid input filename".to_owned()))?;
            let root_archive = normalize_archive_entry_path(root_name)?;
            if seen.insert(root_archive.clone()) {
                items.push(InputItem {
                    disk_path: raw_input.clone(),
                    archive_path: root_archive,
                    is_dir: true,
                    size: 0,
                    mode: None,
                    symlink_target: None,
                });
            }
            walker_roots.clear();
            for child in fs::read_dir(raw_input)? {
                let child = child?;
                walker_roots.push((child.path(), base_parent.to_path_buf(), 1));
            }
        }

        for (walk_root, prefix_base, depth_offset) in walker_roots {
            for entry_res in WalkDir::new(&walk_root).follow_links(false) {
                let entry = entry_res.map_err(|e| RustyRarError::Io(e.into()))?;
                let rel = entry
                    .path()
                    .strip_prefix(&prefix_base)
                    .unwrap_or(entry.path());
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let archive_path = normalize_archive_entry_path(&rel_str)?;
                if archive_path.is_empty() {
                    continue;
                }
                if !seen.insert(archive_path.clone()) {
                    continue;
                }

                #[cfg(unix)]
                {
                    let item = collect_unix_entry(&entry, raw_input, archive_path, depth_offset)?;
                    total_bytes = total_bytes.saturating_add(item.size);
                    items.push(item);
                }
                #[cfg(not(unix))]
                {
                    let _ = depth_offset;
                    let is_dir = entry.file_type().is_dir();
                    let meta = entry.metadata().ok();
                    let size = if is_dir {
                        0
                    } else {
                        meta.as_ref().map(|m| m.len()).unwrap_or(0)
                    };
                    total_bytes = total_bytes.saturating_add(size);
                    items.push(InputItem {
                        disk_path: entry.path().to_path_buf(),
                        archive_path,
                        is_dir,
                        size,
                        mode: if is_dir { None } else { meta.as_ref().and_then(item_mode) },
                        symlink_target: None,
                    });
                }
            }
        }
    }

    Ok((items, total_bytes))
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
    let archive_size = fs::metadata(archive_path)?.len();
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

    Ok(ArchiveListing {
        archive_path: archive_path.to_path_buf(),
        format,
        format_label: format.label().to_owned(),
        archive_size,
        total_uncompressed,
        total_compressed,
        entry_count,
        folder_count,
        has_encrypted_entries,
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

#[cfg(unix)]
fn collect_unix_entry(
    entry: &walkdir::DirEntry,
    raw_input: &Path,
    archive_path: String,
    depth_offset: usize,
) -> Result<InputItem, RustyRarError> {
    use std::os::unix::fs::FileTypeExt;

    let depth = entry.depth() + depth_offset;
    let disk_path = entry.path().to_path_buf();
    let meta = if depth == 0 {
        fs::metadata(&disk_path)?
    } else {
        fs::symlink_metadata(&disk_path)?
    };
    let ft = meta.file_type();

    if ft.is_symlink() {
        let target_path = fs::read_link(&disk_path)?;
        let target_str = target_path.to_str().ok_or_else(|| {
            RustyRarError::InvalidInput(format!(
                "symlink '{}' has non-UTF-8 target",
                disk_path.display()
            ))
        })?;
        let rel_inside_input = disk_path
            .strip_prefix(raw_input)
            .unwrap_or(&disk_path)
            .to_string_lossy()
            .replace('\\', "/");
        if crate::links::check_symlink_target(&rel_inside_input, target_str).is_ok() {
            return Ok(InputItem {
                disk_path,
                archive_path,
                is_dir: false,
                size: 0,
                mode: item_mode(&meta),
                symlink_target: Some(target_str.to_owned()),
            });
        }
        // Outside or unsafe symlink: if it points to a regular file, store its content; otherwise error.
        if let Ok(target_meta) = fs::metadata(&disk_path) {
            if target_meta.file_type().is_file() {
                return Ok(InputItem {
                    disk_path,
                    archive_path,
                    is_dir: false,
                    size: target_meta.len(),
                    mode: item_mode(&target_meta),
                    symlink_target: None,
                });
            }
        }
        return Err(RustyRarError::InvalidInput(format!(
            "cannot archive symlink '{}' pointing outside input root",
            disk_path.display()
        )));
    }

    if ft.is_dir() {
        return Ok(InputItem {
            disk_path,
            archive_path,
            is_dir: true,
            size: 0,
            mode: None,
            symlink_target: None,
        });
    }

    if ft.is_file() {
        return Ok(InputItem {
            disk_path,
            archive_path,
            is_dir: false,
            size: meta.len(),
            mode: item_mode(&meta),
            symlink_target: None,
        });
    }

    if ft.is_fifo() || ft.is_socket() || ft.is_block_device() || ft.is_char_device() {
        return Err(RustyRarError::InvalidInput(format!(
            "cannot archive special file '{}'",
            disk_path.display()
        )));
    }

    Err(RustyRarError::InvalidInput(format!(
        "unsupported file type at '{}'",
        disk_path.display()
    )))
}

#[cfg(unix)]
fn item_mode(meta: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.mode())
}

#[cfg(not(unix))]
fn item_mode(_meta: &fs::Metadata) -> Option<u32> {
    None
}
