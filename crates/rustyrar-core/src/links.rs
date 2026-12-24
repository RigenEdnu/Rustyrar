#![cfg(unix)]

use std::fs;
use std::io::Read;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::progress::{CancelToken, ProgressTracker};
use crate::security::normalize_archive_entry_path;
use crate::RustyRarError;

const MAX_SYMLINK_TARGET_BYTES: usize = 4096;

#[derive(Debug, Clone)]
pub(crate) enum PendingLinkKind {
    Symlink(String),
    Hardlink(String),
}

#[derive(Debug, Clone)]
pub(crate) struct PendingLink {
    pub entry_path: String,
    pub kind: PendingLinkKind,
}

pub(crate) fn check_symlink_target(link_path: &str, target: &str) -> Result<(), String> {
    if target.is_empty() {
        return Err("symlink target is empty".to_owned());
    }
    if target.contains('\0') {
        return Err("symlink target contains NUL byte".to_owned());
    }
    if target.starts_with('/') {
        return Err("symlink target must be relative".to_owned());
    }

    let parent_depth = link_path
        .rsplit_once('/')
        .map(|(p, _)| p.split('/').filter(|s| !s.is_empty()).count())
        .unwrap_or(0);

    let mut up_count = 0usize;
    let mut seen_normal = false;
    for part in target.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if seen_normal {
                return Err("symlink target cannot contain '..' after path segments".to_owned());
            }
            up_count += 1;
            if up_count > parent_depth {
                return Err("symlink target escapes archive root".to_owned());
            }
        } else {
            seen_normal = true;
        }
    }

    Ok(())
}

impl PendingLink {
    pub(crate) fn symlink(entry: &str, target: &str) -> Result<Self, RustyRarError> {
        let norm = normalize_archive_entry_path(entry)?;
        if norm.is_empty() {
            return Err(RustyRarError::UnsafePath {
                entry: entry.to_owned(),
                reason: "empty link path".to_owned(),
            });
        }
        if let Err(reason) = check_symlink_target(&norm, target) {
            return Err(RustyRarError::UnsafePath {
                entry: entry.to_owned(),
                reason,
            });
        }
        Ok(Self {
            entry_path: norm,
            kind: PendingLinkKind::Symlink(target.to_owned()),
        })
    }

    pub(crate) fn hardlink(entry: &str, source: &str) -> Result<Self, RustyRarError> {
        let norm = normalize_archive_entry_path(entry)?;
        if norm.is_empty() {
            return Err(RustyRarError::UnsafePath {
                entry: entry.to_owned(),
                reason: "empty link path".to_owned(),
            });
        }
        let norm_src = normalize_archive_entry_path(source)?;
        if norm_src.is_empty() {
            return Err(RustyRarError::UnsafePath {
                entry: entry.to_owned(),
                reason: "empty hardlink source".to_owned(),
            });
        }
        Ok(Self {
            entry_path: norm,
            kind: PendingLinkKind::Hardlink(norm_src),
        })
    }
}

pub(crate) fn read_symlink_target(
    entry: &str,
    reader: &mut dyn Read,
) -> Result<String, RustyRarError> {
    let mut buf = Vec::new();
    reader
        .take((MAX_SYMLINK_TARGET_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_SYMLINK_TARGET_BYTES {
        return Err(RustyRarError::UnsafePath {
            entry: entry.to_owned(),
            reason: "symlink target exceeds 4096 bytes".to_owned(),
        });
    }
    String::from_utf8(buf).map_err(|_| RustyRarError::UnsafePath {
        entry: entry.to_owned(),
        reason: "symlink target is not valid UTF-8".to_owned(),
    })
}

fn ensure_real_parent_dirs(
    dest_root: &Path,
    rel_path: &str,
    raw_entry: &str,
    create_missing: bool,
) -> Result<PathBuf, RustyRarError> {
    let mut cur = dest_root.to_path_buf();
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.is_empty() {
        return Err(RustyRarError::UnsafePath {
            entry: raw_entry.to_owned(),
            reason: "empty path".to_owned(),
        });
    }
    for dir_seg in &parts[..parts.len() - 1] {
        cur.push(dir_seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                    return Err(RustyRarError::UnsafePath {
                        entry: raw_entry.to_owned(),
                        reason: format!("parent '{}' is not a real directory", cur.display()),
                    });
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create_missing => {
                fs::create_dir(&cur)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(RustyRarError::InvalidInput(format!(
                    "parent directory '{}' does not exist",
                    cur.display()
                )));
            }
            Err(e) => return Err(e.into()),
        }
    }
    cur.push(parts[parts.len() - 1]);
    Ok(cur)
}

pub(crate) fn create_links(
    dest_root: &Path,
    links: &[PendingLink],
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<(), RustyRarError> {
    for link in links {
        cancel.check()?;
        tracker.set_current_file(&link.entry_path);

        let link_dest = ensure_real_parent_dirs(dest_root, &link.entry_path, &link.entry_path, true)?;

        // For hardlinks, verify source before modifying or removing link_dest.
        let hardlink_source = match &link.kind {
            PendingLinkKind::Hardlink(src_rel) => {
                if src_rel == &link.entry_path {
                    return Err(RustyRarError::InvalidInput(format!(
                        "hardlink '{}' cannot point to itself",
                        link.entry_path
                    )));
                }
                let src_path = ensure_real_parent_dirs(dest_root, src_rel, &link.entry_path, false)?;
                let src_meta = fs::symlink_metadata(&src_path).map_err(|_| {
                    RustyRarError::InvalidInput(format!(
                        "hardlink source '{}' does not exist",
                        src_rel
                    ))
                })?;
                if !src_meta.file_type().is_file() {
                    return Err(RustyRarError::UnsafePath {
                        entry: link.entry_path.clone(),
                        reason: format!("hardlink source '{}' is not a regular file", src_rel),
                    });
                }
                Some(src_path)
            }
            PendingLinkKind::Symlink(_) => None,
        };

        if let Ok(meta) = fs::symlink_metadata(&link_dest) {
            if meta.file_type().is_dir() {
                return Err(RustyRarError::AlreadyExists(link_dest.display().to_string()));
            }
            if !overwrite {
                return Err(RustyRarError::AlreadyExists(link_dest.display().to_string()));
            }
            fs::remove_file(&link_dest)?;
        }

        match &link.kind {
            PendingLinkKind::Symlink(target) => {
                symlink(target, &link_dest)?;
            }
            PendingLinkKind::Hardlink(_) => {
                let src_path = hardlink_source.expect("verified above");
                if fs::hard_link(&src_path, &link_dest).is_err() {
                    fs::copy(&src_path, &link_dest)?;
                }
            }
        }
        tracker.inc_files(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_symlink_target;

    #[test]
    fn symlink_target_rules() {
        for (link, target) in [
            ("a/l", "b"),
            ("a/l", "../x"),
            ("a/b/l", "../../x/y"),
            ("l", "./x"),
            ("a/l", ".."),
        ] {
            assert!(check_symlink_target(link, target).is_ok(), "{link} -> {target}");
        }
        for (link, target) in [
            ("a/l", "/etc/passwd"),
            ("a/l", "../../x"),
            ("l", ".."),
            ("a/l", "b/../x"),
            ("a/l", ""),
            ("a/l", "x\0y"),
        ] {
            assert!(check_symlink_target(link, target).is_err(), "{link} -> {target}");
        }
    }
}
