use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::RustyRarError;

/// Sanitize an untrusted archive entry path and resolve it safely inside `dest_root`.
///
/// Enforces strict Zip-Slip protection:
/// - Rejects NUL bytes, drive prefixes (`C:\`), UNC prefixes (`\\host\share`), root `/`, and `..`.
/// - Normalizes Windows and POSIX separators (`\` -> `/`).
/// - Rejects Windows reserved device names (`CON`, `NUL`, `COM1`, etc.).
/// - On Windows, rejects `:`. There `a.exe:Zone.Identifier` is not a file but a stream of `a.exe`,
///   and writing it would replace the Mark of the Web of that file.
/// - Ensures every existing parent directory along the resolved path does not escape
///   `dest_root` via symlinks/junctions.
pub fn sanitize_extract_path(dest_root: &Path, raw_entry_path: &str) -> Result<PathBuf, RustyRarError> {
    let rel = normalize_archive_entry_path(raw_entry_path)?;
    if rel.is_empty() {
        return Err(RustyRarError::UnsafePath {
            entry: raw_entry_path.to_owned(),
            reason: "empty entry path".to_owned(),
        });
    }

    let mut out = dest_root.to_path_buf();
    for segment in rel.split('/') {
        if cfg!(windows) && segment.contains(':') {
            return Err(RustyRarError::UnsafePath {
                entry: raw_entry_path.to_owned(),
                reason: "':' in a file name is forbidden on Windows".to_owned(),
            });
        }
        if is_windows_reserved_name(segment) {
            return Err(RustyRarError::UnsafePath {
                entry: raw_entry_path.to_owned(),
                reason: format!("reserved Windows device name '{segment}'"),
            });
        }
        out.push(segment);
    }

    verify_contained_path(dest_root, &out, raw_entry_path)?;
    Ok(out)
}

/// Normalize an archive entry path into clean forward-slash relative segments.
/// Rejects path traversal (`..`), absolute paths, drive letters, and NUL bytes.
pub fn normalize_archive_entry_path(raw: &str) -> Result<String, RustyRarError> {
    if raw.contains('\0') {
        return Err(RustyRarError::UnsafePath {
            entry: raw.to_owned(),
            reason: "contains NUL byte".to_owned(),
        });
    }

    let slash_norm = raw.replace('\\', "/");
    let trimmed = slash_norm.trim_end_matches('/');

    // Reject explicit Windows drive prefixes like "C:" or UNC "//server/share" even on Linux hosts.
    if slash_norm.starts_with('/')
        || slash_norm.starts_with("//")
        || (slash_norm.as_bytes().get(1) == Some(&b':')
            && slash_norm
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic))
    {
        return Err(RustyRarError::UnsafePath {
            entry: raw.to_owned(),
            reason: "absolute or drive-qualified path is forbidden".to_owned(),
        });
    }

    let mut clean_parts: Vec<&str> = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| RustyRarError::UnsafePath {
                    entry: raw.to_owned(),
                    reason: "non-UTF-8 path segment".to_owned(),
                })?;
                if s == ".." {
                    return Err(RustyRarError::UnsafePath {
                        entry: raw.to_owned(),
                        reason: "parent directory traversal ('..') is forbidden".to_owned(),
                    });
                }
                if !s.is_empty() && s != "." {
                    clean_parts.push(s);
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(RustyRarError::UnsafePath {
                    entry: raw.to_owned(),
                    reason: "parent directory traversal ('..') is forbidden".to_owned(),
                });
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(RustyRarError::UnsafePath {
                    entry: raw.to_owned(),
                    reason: "root or prefix component is forbidden".to_owned(),
                });
            }
        }
    }

    // Double-check split segments directly in case platform Path::components treated backslashes differently.
    for raw_seg in trimmed.split('/') {
        if raw_seg == ".." {
            return Err(RustyRarError::UnsafePath {
                entry: raw.to_owned(),
                reason: "parent directory traversal ('..') is forbidden".to_owned(),
            });
        }
    }

    Ok(clean_parts.join("/"))
}

/// Verify that `target` does not pass through a symlink/junction inside `dest_root`.
///
/// The caller already rejects `..`, drive letters and absolute paths, so only a link
/// inside `dest_root` can lead out. A symlinked `dest_root` itself is allowed because
/// the user explicitly chose that destination directory.
pub fn verify_contained_path(
    dest_root: &Path,
    target: &Path,
    raw_entry_path: &str,
) -> Result<(), RustyRarError> {
    fs::create_dir_all(dest_root)?;

    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;

    // A reparse point (symlink or junction) anywhere inside dest_root can redirect
    // outside dest_root, so treat both like a link. This keeps the fast path for
    // normal files while closing both junction and broken-symlink escapes.
    fn is_reparse_point(meta: &fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            meta.file_type().is_symlink()
                || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        }
        #[cfg(not(windows))]
        {
            meta.file_type().is_symlink()
        }
    }

    let mut link_on_path = false;

    let mut probe = dest_root.to_path_buf();
    if let Ok(rest) = target.strip_prefix(dest_root) {
        for part in rest.components() {
            probe.push(part);
            match fs::symlink_metadata(&probe) {
                Ok(meta) => {
                    if is_reparse_point(&meta) {
                        link_on_path = true;
                        break;
                    }
                }
                // Not created yet, so nothing below it can be a link.
                Err(_) => break,
            }
        }
    }

    // Reject any symlink/reparse point inside dest_root (including broken ones).
    if link_on_path {
        return Err(RustyRarError::UnsafePath {
            entry: raw_entry_path.to_owned(),
            reason: "destination path contains a symbolic link".to_owned(),
        });
    }

    Ok(())
}

/// Marks that change the direction of the text after them (embeddings, overrides and isolates).
/// They are invisible: `invoice\u{202E}fdp.exe` is shown as `invoiceexe.pdf`. The plain marks
/// U+200E, U+200F and U+061C occur in normal Arabic and Hebrew names and cannot do this.
fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Whether a file name can look like another one because of hidden direction marks.
pub fn has_hidden_direction(name: &str) -> bool {
    name.contains(is_direction_control)
}

/// The name with every hidden direction mark written out, for example `[U+202E]`.
/// Only for display: the entry keeps its real name.
pub fn visible_name(name: &str) -> Cow<'_, str> {
    if !has_hidden_direction(name) {
        return Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len() + 8);
    for c in name.chars() {
        if is_direction_control(c) {
            out.push_str(&format!("[U+{:04X}]", c as u32));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_direction_marks_are_written_out() {
        assert!(has_hidden_direction("invoice\u{202E}fdp.exe"));
        assert_eq!(visible_name("invoice\u{202E}fdp.exe"), "invoice[U+202E]fdp.exe");
        assert_eq!(visible_name("a\u{2066}b\u{2069}.txt"), "a[U+2066]b[U+2069].txt");
        for plain in ["報告.pdf", "تقرير\u{200F}.pdf", "\u{200E}שלום.txt", "👩\u{200D}💻.png"] {
            assert!(!has_hidden_direction(plain), "{plain}");
            assert_eq!(visible_name(plain), plain);
        }
    }
    use tempfile::TempDir;

    #[test]
    fn rejects_zip_slip_variants() {
        let dir = TempDir::new().unwrap();
        let bad_cases = [
            "../evil.txt",
            "a/../../evil.txt",
            "..\\..\\Windows\\System32\\cmd.exe",
            "/etc/passwd",
            "C:\\Users\\victim\\bad.txt",
            "D:relative_drive.txt",
            "//server/share/file.txt",
            "dir/CON.txt",
            "nul",
            "foo\0bar.txt",
        ];
        for bad in bad_cases {
            let res = sanitize_extract_path(dir.path(), bad);
            assert!(res.is_err(), "expected Zip-Slip rejection for '{bad}'");
        }
    }

    #[test]
    fn a_colon_is_only_rejected_where_it_names_a_stream() {
        let dir = TempDir::new().unwrap();
        for name in ["a.exe:Zone.Identifier", "docs/a.exe::$DATA", "docs:x/a.txt"] {
            assert_eq!(sanitize_extract_path(dir.path(), name).is_err(), cfg!(windows), "{name}");
        }
    }

    #[test]
    fn accepts_safe_nested_paths() {
        let dir = TempDir::new().unwrap();
        let ok = sanitize_extract_path(dir.path(), "./crates/core/src/lib.rs").unwrap();
        assert!(ok.starts_with(dir.path()));
        assert!(ok.ends_with(Path::new("crates").join("core").join("src").join("lib.rs")));

        let win_sep = sanitize_extract_path(dir.path(), "docs\\readme.md").unwrap();
        assert!(win_sep.ends_with(Path::new("docs").join("readme.md")));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_valid_symlink_parent_escaping_root() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("root");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, root.join("link")).unwrap();

        let err =
            verify_contained_path(&root, &root.join("link/file.txt"), "link/file.txt").unwrap_err();
        assert!(matches!(err, RustyRarError::UnsafePath { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_broken_intermediate_symlink_parent_escaping_root() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        symlink("/outside/not-created", root.join("broken")).unwrap();

        let err = verify_contained_path(&root, &root.join("broken/file.txt"), "broken/file.txt")
            .unwrap_err();
        assert!(matches!(err, RustyRarError::UnsafePath { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_broken_symlink_at_exact_leaf_target() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let target = root.join("broken-leaf");
        symlink("/outside/not-created", &target).unwrap();

        let err = verify_contained_path(&root, &target, "broken-leaf").unwrap_err();
        assert!(matches!(err, RustyRarError::UnsafePath { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn accepts_normal_non_symlink_nested_path_with_missing_parents() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let target = root.join("new-parent/nested/file.txt");

        verify_contained_path(&root, &target, "new-parent/nested/file.txt").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn accepts_symlinked_dest_root_without_inner_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let real_root = tmp.path().join("real-root");
        let link_root = tmp.path().join("link-root");
        fs::create_dir_all(&real_root).unwrap();
        symlink(&real_root, &link_root).unwrap();
        let target = link_root.join("nested/file.txt");

        verify_contained_path(&link_root, &target, "nested/file.txt").unwrap();
    }
}
