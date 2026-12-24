use std::fs::{self, File};
use std::io;
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

pub(crate) fn create_output_file(target: &Path, mode: Option<u32>) -> io::Result<File> {
    #[cfg(unix)]
    {
        if let Ok(meta) = fs::symlink_metadata(target) {
            if meta.file_type().is_file() {
                fs::remove_file(target)?;
            }
        }
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        if let Some(m) = mode.map(|m| m & 0o777).filter(|&m| m != 0) {
            opts.mode(m);
        }
        opts.open(target)
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        File::create(target)
    }
}
