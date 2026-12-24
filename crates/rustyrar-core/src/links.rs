#![cfg(unix)]

use std::io::Read;
use std::path::Path;

use crate::progress::{CancelToken, ProgressTracker};
use crate::RustyRarError;

pub(crate) struct PendingLink;

pub(crate) fn check_symlink_target(_link_path: &str, _target: &str) -> Result<(), String> {
    Err("unimplemented".to_owned())
}

impl PendingLink {
    pub(crate) fn symlink(entry: &str, _target: &str) -> Result<Self, RustyRarError> {
        Err(RustyRarError::UnsafePath {
            entry: entry.to_owned(),
            reason: "unimplemented".to_owned(),
        })
    }

    pub(crate) fn hardlink(entry: &str, _source: &str) -> Result<Self, RustyRarError> {
        Err(RustyRarError::UnsafePath {
            entry: entry.to_owned(),
            reason: "unimplemented".to_owned(),
        })
    }
}

pub(crate) fn read_symlink_target(entry: &str, _reader: &mut dyn Read) -> Result<String, RustyRarError> {
    Err(RustyRarError::UnsafePath {
        entry: entry.to_owned(),
        reason: "unimplemented".to_owned(),
    })
}

pub(crate) fn create_links(
    _dest_root: &Path,
    _links: &[PendingLink],
    _overwrite: bool,
    _tracker: &ProgressTracker,
    _cancel: &CancelToken,
) -> Result<(), RustyRarError> {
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
