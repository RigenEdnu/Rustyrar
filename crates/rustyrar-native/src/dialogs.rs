use crate::i18n::{Language, tr};
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs a PowerShell dialog script and reads the answer as UTF-8, so names
/// with letters such as ş, ğ, ı or é are not damaged.
#[cfg(windows)]
fn run_ps(script: &str) -> Option<String> {
    let full =
        format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); {script}");
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-STA",
            "-Command",
            &full,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = match String::from_utf8(out.stdout) {
        Ok(text) => text,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    };
    let s = s.trim().to_owned();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(windows)]
fn ps_quote(text: &str) -> String {
    text.replace('\'', "''")
}

#[cfg(windows)]
pub fn open_archive_dialog(lang: Language) -> Option<PathBuf> {
    let title = ps_quote(tr(lang, "Open Archive — RustyRAR"));
    let filter_name = ps_quote(tr(lang, "Supported Archives"));
    let script = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Title = '{title}'
$d.Filter = '{filter_name} (*.zip;*.rar;*.7z;*.tar;*.gz;*.tgz;*.zst;*.tbz2)|*.zip;*.rar;*.7z;*.tar;*.gz;*.tgz;*.zst;*.tar.gz;*.tar.zst'
if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.FileName) }}
"#
    );
    run_ps(&script).map(PathBuf::from)
}

#[cfg(windows)]
pub fn pick_files_dialog(lang: Language) -> Vec<PathBuf> {
    let title = ps_quote(tr(lang, "Select Files to Compress"));
    let filter_name = ps_quote(tr(lang, "All Files"));
    let script = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Title = '{title}'
$d.Multiselect = $true
$d.Filter = '{filter_name} (*.*)|*.*'
if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write(($d.FileNames -join "`n")) }}
"#
    );
    run_ps(&script)
        .map(|s| {
            s.lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| PathBuf::from(l.trim()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn pick_folder_dialog(lang: Language, title_key: &str) -> Option<PathBuf> {
    let safe_title = ps_quote(tr(lang, title_key));
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = '{safe_title}'; \
         if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.SelectedPath) }}"
    );
    run_ps(&script).map(PathBuf::from)
}

#[cfg(windows)]
pub fn save_archive_dialog(lang: Language, default_name: &str, ext: &str) -> Option<PathBuf> {
    let title = ps_quote(tr(lang, "Save Archive — RustyRAR"));
    let safe_name = ps_quote(default_name);
    let safe_ext = ps_quote(ext);
    let filter_name = ps_quote(tr(lang, "Archive"));
    let all_name = ps_quote(tr(lang, "All Files"));
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.SaveFileDialog; \
         $d.Title = '{title}'; \
         $d.FileName = '{safe_name}'; \
         $d.Filter = '{filter_name} (*.{safe_ext})|*.{safe_ext}|{all_name} (*.*)|*.*'; \
         if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.FileName) }}"
    );
    run_ps(&script).map(PathBuf::from)
}

#[cfg(windows)]
pub fn pick_rar_exe_dialog(lang: Language) -> Option<PathBuf> {
    let title = ps_quote(tr(lang, "Select WinRAR Rar.exe"));
    let all_name = ps_quote(tr(lang, "All Files"));
    let script = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Title = '{title}'
$d.Filter = 'Rar.exe|Rar.exe;rar.exe|*.exe|*.exe|{all_name} (*.*)|*.*'
if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.FileName) }}
"#
    );
    run_ps(&script).map(PathBuf::from)
}

#[cfg(target_os = "linux")]
pub fn open_archive_dialog(lang: Language) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr(lang, "Open Archive — RustyRAR"))
        .add_filter(
            tr(lang, "Archives"),
            &[
                "zip", "rar", "7z", "tar", "gz", "tgz", "zst", "zstd", "tzst",
            ],
        )
        .add_filter(tr(lang, "All files"), &["*"])
        .pick_file()
}

#[cfg(target_os = "linux")]
pub fn pick_files_dialog(lang: Language) -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr(lang, "Select Files to Compress"))
        .pick_files()
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
pub fn pick_folder_dialog(lang: Language, title_key: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr(lang, title_key))
        .pick_folder()
}

#[cfg(target_os = "linux")]
pub fn save_archive_dialog(lang: Language, default_name: &str, ext: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr(lang, "Save Archive — RustyRAR"))
        .set_file_name(default_name)
        .add_filter(tr(lang, "Archive"), &[ext])
        .save_file()
}

#[cfg(target_os = "linux")]
pub fn pick_rar_exe_dialog(lang: Language) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr(lang, "Select RAR executable"))
        .pick_file()
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn open_archive_dialog(_lang: Language) -> Option<PathBuf> {
    None
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn pick_files_dialog(_lang: Language) -> Vec<PathBuf> {
    Vec::new()
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn pick_folder_dialog(_lang: Language, _title_key: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn save_archive_dialog(_lang: Language, _default_name: &str, _ext: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn pick_rar_exe_dialog(_lang: Language) -> Option<PathBuf> {
    None
}
