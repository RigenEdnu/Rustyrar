//! Other file systems to test with.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;
use tempfile::TempDir;

/// A disk image without extended attributes and without a rename that never replaces, detached when
/// dropped. There macOS keeps the attributes of `x` in a file `._x`, which an archive can name.
pub struct Disk {
    pub mount: PathBuf,
    _tmp: TempDir,
}

/// The file systems to try, with an image size that each accepts.
const DISKS: [(&str, &str); 2] = [("ExFAT", "20m"), ("MS-DOS FAT32", "40m")];

impl Disk {
    /// `None`, with a message, if this system cannot make or attach such an image.
    fn new((file_system, size): (&str, &str)) -> Option<Self> {
        let tmp = TempDir::new().unwrap();
        let image = tmp.path().join("disk.dmg");
        let mount = tmp.path().join("mnt");
        fs::create_dir(&mount).unwrap();
        let run = |command: &mut Command| command.status().is_ok_and(|status| status.success());
        let made = run(Command::new("hdiutil")
            .args([
                "create",
                "-quiet",
                "-size",
                size,
                "-fs",
                file_system,
                "-volname",
                "RRTEST",
            ])
            .arg(&image))
            && run(Command::new("hdiutil")
                .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                .arg(&mount)
                .arg(&image));
        if !made {
            // Written directly, so that the test runner does not hide it.
            let message = "hdiutil cannot make or attach an image";
            let _ = writeln!(std::io::stderr(), "NOT TESTED on {file_system}: {message}");
            return None;
        }
        Some(Self { mount, _tmp: tmp })
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let detach = || {
            let mut command = Command::new("hdiutil");
            command
                .args(["detach", "-quiet", "-force"])
                .arg(&self.mount);
            command.status().is_ok_and(|status| status.success())
        };
        // On a busy Mac, the system can still use a new disk for a moment.
        let detached = (0..10).any(|attempt| {
            if attempt > 0 {
                sleep(Duration::from_secs(1));
            }
            detach()
        });
        if !detached {
            let message = format!("a test image is still mounted at {}", self.mount.display());
            // A second panic would abort without the first one's message.
            assert!(std::thread::panicking(), "{message}");
            eprintln!("{message}");
        }
    }
}

pub fn disks() -> impl Iterator<Item = Disk> {
    DISKS.into_iter().filter_map(Disk::new)
}
