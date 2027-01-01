#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod context_menu;
mod delete_source;
#[cfg(windows)]
mod drag_out;
mod dialogs;
mod i18n;
#[cfg(target_os = "macos")]
mod macos_open;
mod mica;
mod filename;
mod rtl;
#[cfg(windows)]
mod updater;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Id, Layout, Margin, Rect, RichText, Rounding,
    ScrollArea, Sense, Stroke, UiBuilder, Vec2, pos2, vec2,
};
use mica::{ACCENT, Icon, Kind, Palette};
use rustyrar_core::{
    create_archive, extract_archive, list_archive_with, test_archive, ArchiveEntry, ArchiveFormat,
    ArchiveListing, CancelToken, CompressionLevel, CreateOptions, ExtractOptions, ExtractTarget, NameEncoding,
    OperationSummary, PreviewContent, ProgressTracker, RustyRarError, TestSummary, SkippedEntry,
};
use delete_source::Sources;
use i18n::Language;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

const APP_TITLE: &str = "RustyRAR";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_URL: &str = "https://github.com/Sujalx77/Rustyrar";
const FILTER_ID: &str = "filter_entries";

fn fmt_bytes(b: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bf = b as f64;
    if bf >= GB {
        format!("{:.2} GB", bf / GB)
    } else if bf >= MB {
        format!("{:.1} MB", bf / MB)
    } else if bf >= KB {
        format!("{:.1} KB", bf / KB)
    } else {
        format!("{b} B")
    }
}

fn load_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../desktop/src-tauri/icons/128x128.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    })
}

/// Temp folder that holds the files opened from an archive.
fn open_temp_root() -> PathBuf {
    std::env::temp_dir().join("RustyRAR").join("open")
}

/// Temp folder for the files this run opens from archives.
fn open_temp_dir() -> PathBuf {
    open_temp_root().join(std::process::id().to_string())
}

/// Temp folder that holds the files a drag takes out of the app.
fn drag_temp_dir() -> PathBuf {
    std::env::temp_dir()
        .join("RustyRAR")
        .join("drag")
        .join(std::process::id().to_string())
}

/// Removes the temp folders of earlier runs, so the temp folder stays small.
/// The folders of this run are kept.
fn cleanup_old_open_dirs() {
    let own = std::process::id().to_string();
    let roots = [
        open_temp_root(),
        drag_temp_dir().parent().map(PathBuf::from).unwrap_or_default(),
    ];
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy() == own {
                continue;
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Removes the temp folders of this run when the app closes.
fn cleanup_own_open_dir() {
    for dir in [open_temp_dir(), drag_temp_dir()] {
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(parent) = dir.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
    let _ = std::fs::remove_dir(std::env::temp_dir().join("RustyRAR"));
}

/// Commands of the toolbar, the menus and the details panel.
#[derive(Clone, Copy)]
enum Action {
    Add,
    Open,
    ExtractHere,
    ExtractFolder,
    ExtractTo,
    Smart,
    Test,
    SetNameEncoding(NameEncoding),
    SaveUtf8Copy,
    Find,
    Info,
    Settings,
    ClearView,
    #[cfg(windows)]
    DragOut,
}

/// Segoe UI keeps room under the letters, so centred text looks low. This moves every glyph up by
/// a part of the font size, and the text of all controls sits in the middle.
#[cfg(windows)]
const TEXT_LIFT: f32 = -0.064;

fn setup_fonts(ctx: &egui::Context, lang: Language) {
    use egui::FontFamily;
    let mut fonts = system_fonts(lang);
    // egui panics on a family that is not registered, so "semi" exists on every system.
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut semi = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    #[cfg(windows)]
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\seguisb.ttf") {
        let mut font = egui::FontData::from_owned(bytes);
        font.tweak.y_offset_factor = TEXT_LIFT;
        fonts.font_data.insert("segoe_semi".into(), font);
        semi.insert(0, "segoe_semi".into());
    }
    fonts.families.insert(FontFamily::Name("semi".into()), semi);
    ctx.set_fonts(fonts);
}

#[cfg(windows)]
fn system_fonts(lang: Language) -> egui::FontDefinitions {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        let mut font = FontData::from_owned(bytes);
        font.tweak.y_offset_factor = TEXT_LIFT;
        fonts.font_data.insert("segoe".into(), font);
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".into());
    }
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\consola.ttf") {
        fonts
            .font_data
            .insert("consola".into(), FontData::from_owned(bytes));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consola".into());
    }
    // Persian and Arabic letters, so a Persian interface shows joined letters.
    let persian = [
        "C:\\Windows\\Fonts\\tahoma.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
        "C:\\Windows\\Fonts\\ARIALUNI.TTF",
    ];
    for path in persian {
        if let Ok(bytes) = std::fs::read(path) {
            let name: String = path.rsplit('\\').next().unwrap_or("persian").to_owned();
            fonts.font_data.insert(name.clone().into(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push(name.clone().into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name.into());
            break;
        }
    }
    // Chinese, Japanese and Korean glyphs, so a CJK interface shows no empty boxes.
    // Latin text still uses the fonts above, because these fonts are added last.
    // A Japanese interface gets a Japanese font first, so the glyph shapes fit.
    let chinese = [
        "C:\\Windows\\Fonts\\Deng.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];
    let japanese = [
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "C:\\Windows\\Fonts\\meiryo.ttc",
        "C:\\Windows\\Fonts\\msgothic.ttc",
    ];
    let order: [&[&str]; 2] = if lang == Language::Ja {
        [&japanese, &chinese]
    } else {
        [&chinese, &japanese]
    };
    for group in order {
        let found = group
            .iter()
            .find_map(|p| std::fs::read(p).ok().map(|bytes| (p, bytes)));
        if let Some((path, bytes)) = found {
            let name: String = path
                .rsplit('\\')
                .next()
                .unwrap_or("cjk")
                .to_owned();
            let mut font = FontData::from_owned(bytes);
            font.tweak.y_offset_factor = TEXT_LIFT;
            if name == "YuGothM.ttc" {
                // Yu Gothic sits higher than Segoe UI, so mixed text would not line up.
                font.tweak.y_offset_factor += 0.28;
            }
            fonts.font_data.insert(name.clone().into(), font);
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push(name.clone().into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name.into());
        }
    }
    fonts
}

#[cfg(target_os = "macos")]
fn system_fonts(_lang: Language) -> egui::FontDefinitions {
    use egui::{FontData, FontDefinitions, FontFamily};
    let candidates = [
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ];
    let mut fonts = FontDefinitions::default();
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk".into(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push("cjk".into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("cjk".into());
            break;
        }
    }
    fonts
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_fonts(_lang: Language) -> egui::FontDefinitions {
    egui::FontDefinitions::default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    /// Follows the light or dark setting of the operating system.
    System,
    Dark,
    Light,
}

impl ThemeMode {
    /// Every mode with its name in the options menu.
    const ALL: [(ThemeMode, &str); 3] = [
        (ThemeMode::System, "System Theme"),
        (ThemeMode::Light, "Light Theme"),
        (ThemeMode::Dark, "Dark Theme"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitPreset {
    None,
    Mb10,
    Mb100,
    Mb700,
    Gb2,
    Gb4,
    Custom,
}

impl SplitPreset {
    fn label(self, lang: Language) -> String {
        match self {
            Self::None => i18n::tr_ui(lang, "Single file").to_owned(),
            Self::Mb10 => "10 MB".to_owned(),
            Self::Mb100 => "100 MB".to_owned(),
            Self::Mb700 => "700 MB (CD)".to_owned(),
            Self::Gb2 => "2 GB".to_owned(),
            Self::Gb4 => "4 GB (FAT32)".to_owned(),
            Self::Custom => i18n::tr_ui(lang, "Custom").to_owned(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitUnit {
    Kb,
    Mb,
    Gb,
}

impl SplitUnit {
    const ALL: [SplitUnit; 3] = [SplitUnit::Kb, SplitUnit::Mb, SplitUnit::Gb];

    fn label(self) -> &'static str {
        match self {
            Self::Kb => "KB",
            Self::Mb => "MB",
            Self::Gb => "GB",
        }
    }

    fn bytes(self) -> u64 {
        match self {
            Self::Kb => 1024,
            Self::Mb => 1024 * 1024,
            Self::Gb => 1024 * 1024 * 1024,
        }
    }
}

/// Parses a custom volume size: a number and a KB/MB/GB unit.
fn split_size_bytes(text: &str, unit: SplitUnit) -> Result<u64, String> {
    let raw = text.trim().replace(',', ".");
    let value: f64 = raw.parse().map_err(|_| "invalid number".to_owned())?;
    if !value.is_finite() || value <= 0.0 {
        return Err("invalid number".to_owned());
    }
    let bytes = value * unit.bytes() as f64;
    if bytes < 4096.0 || bytes > u64::MAX as f64 {
        return Err("size out of range".to_owned());
    }
    Ok(bytes.round() as u64)
}

#[derive(Clone)]
enum LaunchMode {
    Normal(Option<PathBuf>),
    QuickExtract {
        archive: PathBuf,
        target: ExtractTarget,
    },
    QuickCreate {
        output: PathBuf,
        inputs: Vec<PathBuf>,
        /// Deletes the source files after the new archive is written.
        delete_source: bool,
        volume_size: Option<u64>,
    },
    QuickTest {
        archive: PathBuf,
    },
    /// Opens the main window with the create dialog already filled in.
    AddToArchive {
        inputs: Vec<PathBuf>,
    },
}

fn parse_launch_mode() -> LaunchMode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return LaunchMode::Normal(None);
    }
    if args[0].eq_ignore_ascii_case(std::ffi::OsStr::new("extract")) {
        let mut to_folder = false;
        let mut archive = None;
        for a in &args[1..] {
            if a == "--to-folder" {
                to_folder = true;
            } else if a == "--here" {
                to_folder = false;
            } else if !a.as_encoded_bytes().starts_with(b"--") {
                archive = Some(PathBuf::from(a));
            }
        }
        if let Some(p) = archive {
            let target = if to_folder {
                ExtractTarget::ToFolder
            } else {
                ExtractTarget::Here
            };
            return LaunchMode::QuickExtract { archive: p, target };
        }
    }
    if args[0].eq_ignore_ascii_case(std::ffi::OsStr::new("create")) {
        let mut delete_source = false;
        let mut volume_size = None;
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut idx = 1usize;
        while idx < args.len() {
            let a = &args[idx];
            let lossy = a.to_string_lossy();
            if a == "--delete" {
                delete_source = true;
            } else if (a == "--split" || a == "-v") && idx + 1 < args.len() {
                idx += 1;
                volume_size = rustyrar_core::parse_volume_size(&args[idx].to_string_lossy()).ok();
            } else if let Some(val) = lossy.strip_prefix("--split=") {
                volume_size = rustyrar_core::parse_volume_size(val).ok();
            } else if !a.as_encoded_bytes().starts_with(b"-") {
                paths.push(PathBuf::from(a));
            }
            idx += 1;
        }
        if paths.len() >= 2 {
            let mut paths = merge_split_paths(paths);
            let output = paths.remove(0);
            return LaunchMode::QuickCreate {
                output,
                inputs: paths,
                delete_source,
                volume_size,
            };
        }
    }
    if args[0].eq_ignore_ascii_case(std::ffi::OsStr::new("test")) {
        let archive = args[1..]
            .iter()
            .find(|a| !a.as_encoded_bytes().starts_with(b"--"))
            .map(PathBuf::from);
        if let Some(p) = archive {
            return LaunchMode::QuickTest { archive: p };
        }
    }
    if args[0].eq_ignore_ascii_case(std::ffi::OsStr::new("add")) {
        let inputs: Vec<PathBuf> = merge_split_paths(
            args[1..]
                .iter()
                .filter(|a| !a.as_encoded_bytes().starts_with(b"--"))
                .map(PathBuf::from)
                .collect(),
        );
        if !inputs.is_empty() {
            return LaunchMode::AddToArchive { inputs };
        }
    }
    LaunchMode::Normal(first_existing_path(&args))
}

/// Returns the first argument that names an existing path, and skips flags
/// that macOS Finder adds when it starts the app (`-psn_0_1234`, `-Apple...`).
fn first_existing_path(args: &[std::ffi::OsString]) -> Option<PathBuf> {
    for a in args {
        if is_launch_flag(a) {
            continue;
        }
        let p = PathBuf::from(a);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// True for the arguments that macOS adds when Finder starts the app.
fn is_launch_flag(arg: &std::ffi::OsStr) -> bool {
    let s = arg.to_string_lossy();
    s.starts_with("-psn_") || s.starts_with("-Apple") || s.starts_with("--")
}

/// Explorer sends the selected paths after `%*`. Some Windows builds send one path
/// that contains a space as several pieces. Join consecutive pieces back into one
/// path when that joined path is the one that exists on disk.
fn merge_split_paths(raw: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        // Grow the candidate while it does not yet name an existing path.
        let mut candidate = raw[i].clone();
        let mut j = i;
        while !candidate.exists() && j + 1 < raw.len() {
            j += 1;
            candidate = PathBuf::from(format!(
                "{} {}",
                candidate.to_string_lossy(),
                raw[j].to_string_lossy()
            ));
        }
        if j > i && candidate.exists() {
            out.push(candidate);
            i = j + 1;
        } else {
            out.push(raw[i].clone());
            i += 1;
        }
    }
    out
}

/// Result of "compress and delete" when the job was cancelled at the end.
const SOURCE_KEPT: &str = "Archive created. The original files were not deleted.";
const DELETE_FAILED: &str = "Archive created, but the source was not deleted";
const DELETE_STOPPED: &str = "Archive created, but only a part of the original files was deleted";

/// Whether "compress and delete" has to keep the source: why, or `None` if it can go.
fn source_kept(skipped: &[SkippedEntry], cancel: &CancelToken, lang: Language) -> Option<String> {
    let kept = i18n::tr_ui(lang, SOURCE_KEPT);
    match skipped_warning(skipped) {
        Some(notes) => Some(format!("{kept} {notes}")),
        None => cancel.is_cancelled().then_some(kept),
    }
}

/// Whether this is an error that the quick window shows as one also after a cancel.
fn stays_visible(message: &str, lang: Language) -> bool {
    // With the reason why the source was kept.
    let kept = message.strip_prefix(&i18n::tr_ui(lang, SOURCE_KEPT));
    kept.is_some_and(|notes| !notes.is_empty())
        || message.starts_with(i18n::tr(lang, DELETE_FAILED))
        || message.starts_with(DELETE_STOPPED)
}

enum OpResult {
    /// The number counts the files without the Mark of the Web, also after an error.
    Extract(Result<OperationSummary, String>, u64),
    Create(Result<OperationSummary, String>),
    Test(Result<TestSummary, String>),
    #[cfg(windows)]
    Update(Result<updater::UpdateInfo, String>),
}

struct SharedState {
    busy: bool,
    status: String,
    /// Name shown on the progress window for the archive being processed.
    archive_name: String,
    /// Destination shown on the progress window (extract target / output folder).
    target_name: String,
    current_file: String,
    progress_pct: f32,
    files_done: u64,
    files_total: u64,
    bytes_done: u64,
    bytes_total: u64,
    speed_mb_s: f64,
    eta_ms: Option<u64>,
    elapsed_ms: u64,
    /// Files ready for a Windows drag-out, set by the background extraction.
    #[cfg(windows)]
    drag_out_files: Option<Vec<PathBuf>>,
    result: Option<OpResult>,
    done: bool,
    had_error: bool,
    /// The status has a warning, so a quick window shows all of it and does not close by itself.
    has_warning: bool,
}

/// What to run again once the user has typed the password.
#[derive(Clone)]
enum PasswordRetry {
    Open(PathBuf),
    Extract {
        archive: PathBuf,
        target: ExtractTarget,
        entries: Vec<String>,
        overwrite: bool,
    },
    Test(PathBuf),
    Preview {
        archive: PathBuf,
    },
}

struct PasswordPrompt {
    retry: PasswordRetry,
    wrong: bool,
    input: String,
    visible: bool,
    focused: bool,
}

/// Free space on the disk is too small for this extract, so the app asks first.
#[derive(Clone)]
struct SpacePrompt {
    needed: u64,
    free: u64,
    dir: PathBuf,
    archive: PathBuf,
    target: ExtractTarget,
    entries: Vec<String>,
    overwrite: bool,
}

/// The extract is larger than 10 GB, so the app asks first.
#[derive(Clone)]
struct LargeExtractPrompt {
    needed: u64,
    archive: PathBuf,
    target: ExtractTarget,
    entries: Vec<String>,
    overwrite: bool,
}

/// The archive looks like a zip bomb (high compression ratio), so the app asks first.
#[derive(Clone)]
struct ZipBombPrompt {
    ratio: u64,
    archive: PathBuf,
    target: ExtractTarget,
    entries: Vec<String>,
    overwrite: bool,
}

/// Files at the destination already exist, so the app asks before it replaces them.
#[derive(Clone)]
struct OverwritePrompt {
    conflicts: usize,
    sample: Vec<String>,
    archive: PathBuf,
    target: ExtractTarget,
    entries: Vec<String>,
}

/// Free bytes on the disk that holds `dir`. `None` when the size is not known.
fn free_space(dir: &std::path::Path) -> Option<u64> {
    let mut path = dir.to_path_buf();
    while !path.exists() {
        if !path.pop() {
            break;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
        };
        return (ok != 0).then_some(free);
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// `Some(true)` for a wrong password, `Some(false)` for a missing one, `None` for other errors.
fn password_issue(err: &str) -> Option<bool> {
    if err == RustyRarError::InvalidPassword.to_string() {
        Some(true)
    } else if err == RustyRarError::PasswordRequired.to_string() {
        Some(false)
    } else {
        None
    }
}

struct RustyRarApp {
    theme: ThemeMode,
    /// Theme in use now, after `ThemeMode::System` is resolved.
    dark: bool,
    /// What the current style was built for: dark or light, and the system theme.
    applied_theme: Option<(bool, Option<egui::Theme>)>,
    backdrop: mica::Backdrop,
    show_details: bool,
    quick_title: String,
    language: Language,
    mode: LaunchMode,
    logo_tex: Option<egui::TextureHandle>,

    // Open archive state
    listing: Option<ArchiveListing>,
    /// Entries whose names have hidden direction marks, so they can show a false file type.
    disguised_names: usize,
    /// Chosen encoding for the unmarked file names of `listing`.
    name_encoding: NameEncoding,
    /// Encoding of the archive that is being read. It belongs to `listing` only after a success.
    open_encoding: NameEncoding,
    current_dir: String,
    /// Text of the editable part of the address bar (folder inside the archive).
    path_input: String,
    archive_password: String,
    last_op: Option<PasswordRetry>,
    password_prompt: Option<PasswordPrompt>,
    filter: String,
    /// Full archive paths of the rows the user selected.
    selected: std::collections::BTreeSet<String>,
    /// Row where a Shift+click range starts.
    select_anchor: Option<String>,
    // Drag (swipe) selection over the file list.
    drag_start: Option<egui::Pos2>,
    drag_base: std::collections::BTreeSet<String>,
    last_error: Option<String>,
    /// Notes of a creation, to show when the new archive is open.
    creation_notes: Option<String>,
    toast: Option<String>,

    // Preview state
    preview_path: Option<String>,
    preview_loading: bool,
    preview_result: Option<Result<PreviewContent, String>>,
    preview_rx: Option<std::sync::mpsc::Receiver<Result<PreviewContent, String>>>,
    preview_texture: Option<egui::TextureHandle>,

    // Create archive modal
    show_create: bool,
    create_output: String,
    create_delete_source: bool,
    create_overwrite: bool,
    create_inputs: Vec<PathBuf>,
    create_format: ArchiveFormat,
    create_level: CompressionLevel,
    create_password: String,
    create_show_password: bool,
    create_split_preset: SplitPreset,
    create_split_custom: String,
    create_split_unit: SplitUnit,
    create_test_after: bool,

    // Extract dialog modal
    show_extract: bool,
    extract_archive: Option<PathBuf>,
    extract_dest: String,
    extract_overwrite: bool,
    extract_new_folder: bool,

    // Settings modal
    show_settings: bool,
    settings_error: Option<String>,
    rar_exe_path: String,
    /// Archive paths shown in the Favourites menu.
    favourites: Vec<PathBuf>,
    #[cfg(windows)]
    ctx_menu_enabled: bool,
    #[cfg(windows)]
    update_info: Option<updater::UpdateInfo>,
    #[cfg(windows)]
    update_checking: bool,
    #[cfg(windows)]
    update_error: Option<String>,
    #[cfg(windows)]
    update_available_dot: bool,

    // Background job state
    cancel: CancelToken,
    shared: Arc<Mutex<SharedState>>,
    /// Set when a quick window shows a success, so it can close by itself.
    quick_close_at: Option<std::time::Instant>,
    quick_close_delay_secs: u64,
    /// True while the drag-out extraction runs and its progress window shows.
    drag_out_active: bool,
    /// Reads an archive in a background thread, so the window keeps drawing.
    open_rx: Option<std::sync::mpsc::Receiver<Result<ArchiveListing, String>>>,
    open_path: Option<PathBuf>,
    /// True when the archive came from a drop and must extract when its list is ready.
    open_then_extract: bool,
    /// A dropped archive still has to extract after the password is typed.
    pending_extract: bool,
    /// Shown before an extract that needs more free space than the disk has.
    space_prompt: Option<SpacePrompt>,
    /// Shown before an extract larger than 10 GB, for safety.
    large_extract_prompt: Option<LargeExtractPrompt>,
    zip_bomb_prompt: Option<ZipBombPrompt>,
    /// Shown before an extract that would replace files that already exist.
    overwrite_prompt: Option<OverwritePrompt>,
}

impl RustyRarApp {
    fn new(cc: &eframe::CreationContext<'_>, mode: LaunchMode) -> Self {
        setup_fonts(&cc.egui_ctx, Self::load_language());
        let logo_tex = {
            let bytes = include_bytes!("../../../desktop/src-tauri/icons/128x128.png");
            image::load_from_memory(bytes).ok().map(|img| {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                cc.egui_ctx
                    .load_texture("logo", color_image, egui::TextureOptions::LINEAR)
            })
        };

        #[cfg(windows)]
        let ctx_menu_enabled = context_menu::status().enabled;
        let saved_rar = Self::load_rar_exe_path()
            .or_else(|| Self::detect_rar_exe().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let mut app = Self {
            theme: Self::load_theme(),
            dark: true,
            applied_theme: None,
            backdrop: mica::Backdrop::new(cc, true),
            show_details: false,
            quick_title: String::new(),
            language: Self::load_language(),
            mode: mode.clone(),
            logo_tex,
            listing: None,
            disguised_names: 0,
            name_encoding: NameEncoding::Auto,
            open_encoding: NameEncoding::Auto,
            current_dir: String::new(),
            path_input: String::new(),
            archive_password: String::new(),
            last_op: None,
            password_prompt: None,
            filter: String::new(),
            selected: std::collections::BTreeSet::new(),
            select_anchor: None,
            drag_start: None,
            drag_base: Default::default(),
            last_error: None,
            creation_notes: None,
            toast: None,
            preview_path: None,
            preview_loading: false,
            preview_result: None,
            preview_rx: None,
            preview_texture: None,
            show_create: false,
            create_output: String::new(),
            create_delete_source: false,
            create_overwrite: true,
            create_inputs: Vec::new(),
            create_format: ArchiveFormat::Zip,
            create_level: CompressionLevel::Normal,
            create_password: String::new(),
            create_show_password: false,
            create_split_preset: SplitPreset::None,
            create_split_custom: String::new(),
            create_split_unit: SplitUnit::Mb,
            create_test_after: false,
            show_extract: false,
            extract_archive: None,
            extract_dest: String::new(),
            extract_overwrite: true,
            extract_new_folder: false,

            show_settings: false,
            settings_error: None,
            rar_exe_path: saved_rar,
            favourites: Self::load_favourites(),
            #[cfg(windows)]
            ctx_menu_enabled,
            #[cfg(windows)]
            update_info: None,
            #[cfg(windows)]
            update_checking: false,
            #[cfg(windows)]
            update_error: None,
            #[cfg(windows)]
            update_available_dot: false,
            cancel: CancelToken::new(),
            shared: Arc::new(Mutex::new(SharedState {
                busy: false,
                status: String::new(),
                archive_name: String::new(),
                target_name: String::new(),
                current_file: String::new(),
                progress_pct: 0.0,
                files_done: 0,
                files_total: 0,
                bytes_done: 0,
                bytes_total: 0,
                speed_mb_s: 0.0,
                eta_ms: None,
                elapsed_ms: 0,
                #[cfg(windows)]
                drag_out_files: None,
                result: None,
                done: false,
                had_error: false,
                has_warning: false,
            })),
            quick_close_at: None,
            quick_close_delay_secs: Self::load_quick_close_delay(),
            drag_out_active: false,
            open_rx: None,
            open_path: None,
            open_then_extract: false,
            pending_extract: false,
            space_prompt: None,
            large_extract_prompt: None,
            zip_bomb_prompt: None,
            overwrite_prompt: None,
        };

        match mode {
            LaunchMode::Normal(Some(p)) => app.open_archive(p),
            LaunchMode::QuickExtract { archive, target } => {
                app.start_extract(archive, target, Vec::new(), true);
            }
            LaunchMode::QuickCreate {
                output,
                inputs,
                delete_source,
                volume_size,
            } => {
                // The output extension decides the format, so "file.7z" makes a 7z archive.
                let format = rustyrar_core::detect_by_extension(&output)
                    .unwrap_or(ArchiveFormat::Zip);
                app.start_create_direct(
                    inputs,
                    output,
                    format,
                    CompressionLevel::Normal,
                    None,
                    volume_size,
                    delete_source,
                    false,
                );
            }
            LaunchMode::QuickTest { archive } => {
                app.start_test(archive);
            }
            LaunchMode::AddToArchive { inputs } => {
                app.create_inputs = inputs;
                app.show_create = true;
            }
            LaunchMode::Normal(None) => {
                // Silent background update check on startup
                #[cfg(windows)]
                app.trigger_update_check(cc.egui_ctx.clone());
            }
        }
        app
    }

    fn palette(&self) -> Palette {
        mica::palette(self.dark)
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let system = ctx.system_theme();
        let dark = match self.theme {
            ThemeMode::System => system != Some(egui::Theme::Light),
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
        };
        if self.applied_theme == Some((dark, system)) {
            return;
        }
        self.applied_theme = Some((dark, system));
        self.dark = dark;
        self.backdrop.set_dark(dark);
        // Otherwise egui changes to its own style when the system theme changes.
        ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        let p = self.palette();

        let mut style = (*ctx.style()).clone();
        let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        // With Mica the window is transparent and Windows paints the background.
        v.panel_fill = if self.backdrop.active { Color32::TRANSPARENT } else { p.base };
        v.window_fill = p.popup;
        v.window_rounding = Rounding::same(9.0);
        v.menu_rounding = Rounding::same(8.0);
        v.window_stroke = Stroke::new(1.0_f32, p.line);
        v.extreme_bg_color = p.field;
        v.hyperlink_color = p.icon;
        v.selection.bg_fill = p.selected;
        v.selection.stroke = Stroke::new(1.0_f32, p.text);
        v.widgets.noninteractive.fg_stroke.color = p.text;
        v.widgets.noninteractive.bg_stroke.color = p.line;
        for (w, fill) in [
            (&mut v.widgets.inactive, p.button),
            (&mut v.widgets.hovered, p.hover),
            (&mut v.widgets.active, p.hover),
            (&mut v.widgets.open, p.button),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0_f32, p.line);
            w.fg_stroke.color = p.text;
            w.rounding = Rounding::same(6.0);
            w.expansion = 0.0;
        }
        style.visuals = v;
        style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.window_margin = Margin::same(16.0);
        ctx.set_style(style);
    }

    fn open_archive(&mut self, path: PathBuf) {
        self.open_archive_with(path, false);
    }

    /// Reads the archive in a background thread, so the window stays responsive.
    /// With `then_extract` the app extracts the archive to its own folder as soon as
    /// the file list is ready. A dropped archive uses this path.
    fn open_archive_with(&mut self, path: PathBuf, then_extract: bool) {
        // A password typed for one archive must not be reused for the next one.
        self.archive_password.clear();
        self.password_prompt = None;
        self.creation_notes = None;
        self.read_archive(path, then_extract, NameEncoding::Auto);
    }

    /// Reads the file list with the password in use and the given name encoding.
    fn read_archive(&mut self, path: PathBuf, then_extract: bool, encoding: NameEncoding) {
        self.open_encoding = encoding;
        let (tx, rx) = std::sync::mpsc::channel();
        self.open_rx = Some(rx);
        self.open_path = Some(path.clone());
        self.open_then_extract = then_extract;
        self.pending_extract = false;
        {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let mut s = self.shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.files_done = 0;
            s.files_total = 0;
            s.bytes_done = 0;
            s.bytes_total = 0;
            s.speed_mb_s = 0.0;
            s.eta_ms = None;
            s.elapsed_ms = 0;
            s.current_file.clear();
            s.archive_name = name.clone();
            s.target_name.clear();
            s.status = i18n::trf(self.language, "Reading {}...", &[&name]);
        }
        let password = (!self.archive_password.is_empty()).then(|| self.archive_password.clone());
        thread::spawn(move || {
            let res = list_archive_with(&path, password.as_deref(), encoding).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    /// Takes the result of the background open, then extracts when it came from a drop.
    fn poll_open(&mut self) {
        let Some(rx) = &self.open_rx else {
            return;
        };
        let res = match rx.try_recv() {
            Ok(res) => res,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.open_rx = None;
                self.open_path = None;
                self.open_then_extract = false;
                self.shared.lock().unwrap().busy = false;
                return;
            }
        };
        self.open_rx = None;
        let path = self.open_path.take();
        let then_extract = std::mem::replace(&mut self.open_then_extract, false);
        self.shared.lock().unwrap().busy = false;
        match res {
            Ok(listing) => {
                if let Some(path) = path.clone() {
                    self.apply_listing(path, listing);
                }
                if then_extract {
                    if let Some(path) = path {
                        self.start_extract(path, ExtractTarget::Here, Vec::new(), false);
                    }
                }
            }
            Err(e) => {
                // The archive needs a password. Keep the extract for later.
                self.pending_extract = then_extract;
                let retry = path.map(PasswordRetry::Open);
                self.handle_op_error(e, retry);
            }
        }
    }

    /// Shows a file list that came from the disk.
    fn apply_listing(&mut self, path: PathBuf, listing: ArchiveListing) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.toast = Some(i18n::trf(
            self.language,
            "Opened {} ({} files)",
            &[&name, &listing.entry_count.to_string()],
        ));
        self.disguised_names = listing
            .entries
            .iter()
            .filter(|e| rustyrar_core::has_hidden_direction(&e.path))
            .count();
        self.listing = Some(listing);
        self.name_encoding = self.open_encoding;
        self.current_dir.clear();
        self.path_input.clear();
        // A filter typed for an earlier archive must not flatten the new one.
        self.filter.clear();
        self.selected.clear();
        self.select_anchor = None;
        self.last_error = self.creation_notes.take();
    }

    /// Shows the error, or asks for the password if that is what went wrong.
    fn handle_op_error(&mut self, err: String, retry: Option<PasswordRetry>) {
        if let (Some(wrong), Some(retry)) = (password_issue(&err), retry) {
            self.password_prompt = Some(PasswordPrompt {
                retry,
                wrong,
                input: String::new(),
                visible: false,
                focused: false,
            });
            self.last_error = None;
        } else {
            self.last_error = Some(err);
        }
    }

    fn submit_password(&mut self) {
        let Some(prompt) = self.password_prompt.take() else {
            return;
        };
        self.archive_password = prompt.input;
        self.last_error = None;
        match prompt.retry {
            PasswordRetry::Open(path) => self.open_with_current_password(path),
            PasswordRetry::Extract {
                archive,
                target,
                entries,
                overwrite,
            } => self.start_extract(archive, target, entries, overwrite),
            PasswordRetry::Test(path) => self.start_test(path),
            PasswordRetry::Preview { archive: _ } => {
                // Re-run the preview with the typed password.
                self.preview_path = None;
                self.preview_result = None;
                self.preview_texture = None;
                self.preview_loading = false;
            }
        }
    }

    /// Tries the typed password. An empty one only moves the focus back to the field.
    fn accept_password(&mut self) {
        match &mut self.password_prompt {
            Some(prompt) if prompt.input.is_empty() => prompt.focused = false,
            _ => self.submit_password(),
        }
    }

    /// Password field and its messages. Returns `true` when Enter was pressed.
    fn password_fields(ui: &mut egui::Ui, p: &Palette, lang: Language, prompt: &mut PasswordPrompt) -> bool {
        let (PasswordRetry::Open(path)
        | PasswordRetry::Test(path)
        | PasswordRetry::Extract { archive: path, .. }
        | PasswordRetry::Preview { archive: path }) = &prompt.retry;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let ask = i18n::trf(lang, "Enter the password for {}", &[&name]);
        ui.add(egui::Label::new(RichText::new(ask).size(13.0)).truncate());
        let width = ui.available_width();
        let show_password = i18n::tr_ui(lang, "Show password");
        let secret = Some((&mut prompt.visible, show_password.as_str()));
        let field = mica::text_field(ui, p, &mut prompt.input, "", width, secret);
        if !prompt.focused {
            field.request_focus();
            prompt.focused = true;
        }
        if prompt.wrong {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                mica::icon(ui.painter(), r.center(), 14.0, Icon::Warn, p.error);
                let wrong = i18n::tr_ui(lang, "Incorrect password. Try again.");
                ui.label(RichText::new(wrong).size(13.0).color(p.error));
            });
        }
        field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }

    fn open_with_current_password(&mut self, path: PathBuf) {
        let pw = (!self.archive_password.is_empty()).then_some(self.archive_password.as_str());
        match list_archive_with(&path, pw, self.open_encoding) {
            Ok(listing) => {
                self.apply_listing(path.clone(), listing);
                if std::mem::replace(&mut self.pending_extract, false) {
                    self.start_extract(path, ExtractTarget::Here, Vec::new(), false);
                }
            }
            Err(e) => {
                self.handle_op_error(e.to_string(), Some(PasswordRetry::Open(path)));
            }
        }
    }

    /// The chosen name encoding belongs to the open archive. Finder can extract another one.
    fn encoding_for(&self, archive: &std::path::Path) -> NameEncoding {
        match &self.listing {
            Some(l) if l.archive_path == archive => self.name_encoding,
            _ => NameEncoding::Auto,
        }
    }

    /// Returns the compression ratio if the archive looks like a zip bomb.
    fn zip_bomb_ratio(&self, archive: &std::path::Path) -> Option<u64> {
        let pw = if self.archive_password.is_empty() {
            None
        } else {
            Some(self.archive_password.as_str())
        };
        let listing = if let Some(l) = self.listing.as_ref().filter(|l| l.archive_path == archive) {
            l.clone()
        } else {
            rustyrar_core::list_archive(archive, pw).ok()?
        };
        rustyrar_core::zip_bomb_ratio(&listing)
    }

    /// Bytes on the disk that this extract needs. It uses the rows of the open archive.
    fn needed_space(&self, archive: &std::path::Path, selected: &[String]) -> Option<u64> {
        let l = self.listing.as_ref().filter(|l| l.archive_path == archive)?;
        let mut sum = 0u64;
        for entry in &l.entries {
            if entry.is_dir {
                continue;
            }
            if !selected.is_empty() && !selected.contains(&entry.path) {
                continue;
            }
            sum = sum.saturating_add(entry.size);
        }
        Some(sum)
    }

    fn make_tracker(op: &str, shared: Arc<Mutex<SharedState>>) -> ProgressTracker {
        ProgressTracker::new(op, 0, 0, move |ev| {
            if let Ok(mut s) = shared.lock() {
                s.progress_pct = ev.percent as f32;
                s.files_done = ev.files_done;
                s.files_total = ev.files_total;
                s.bytes_done = ev.bytes_done;
                s.bytes_total = ev.bytes_total;
                s.speed_mb_s = ev.speed_mb_s;
                s.eta_ms = ev.eta_ms;
                s.elapsed_ms = ev.elapsed_ms;
                s.current_file = ev.current_file;
            }
        })
    }

    /// Full paths of the selected rows. An empty list means "the whole archive".
    fn selection_for_extract(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }

    /// Starts an extract, but asks first when the disk has too little free space.
    fn start_extract(
        &mut self,
        archive_path: PathBuf,
        target: ExtractTarget,
        selected_entries: Vec<String>,
        overwrite: bool,
    ) {
        self.start_extract_inner(archive_path, target, selected_entries, overwrite, true);
    }

    /// Same as `start_extract`, but the large-extract confirmation is skipped when
    /// `check_large` is false (used after the user already confirmed it).
    fn start_extract_inner(
        &mut self,
        archive_path: PathBuf,
        target: ExtractTarget,
        selected_entries: Vec<String>,
        overwrite: bool,
        check_large: bool,
    ) {
        const LARGE_THRESHOLD: u64 = 10 * 1024 * 1024 * 1024;
        let needed = self.needed_space(&archive_path, &selected_entries).unwrap_or(0);
        if check_large && needed > LARGE_THRESHOLD {
            self.large_extract_prompt = Some(LargeExtractPrompt {
                needed,
                archive: archive_path.clone(),
                target: target.clone(),
                entries: selected_entries.clone(),
                overwrite,
            });
            return;
        }
        // Zip bomb check: high compression ratio with large uncompressed size.
        if check_large {
            if let Some(ratio) = self.zip_bomb_ratio(&archive_path) {
                self.zip_bomb_prompt = Some(ZipBombPrompt {
                    ratio,
                    archive: archive_path.clone(),
                    target: target.clone(),
                    entries: selected_entries.clone(),
                    overwrite,
                });
                return;
            }
        }
        let dir = rustyrar_core::resolve_extract_destination(&archive_path, &target);
        if let (Some(needed), Some(free)) = (
            self.needed_space(&archive_path, &selected_entries),
            free_space(&dir),
        ) {
            if needed > free {
                self.space_prompt = Some(SpacePrompt {
                    needed,
                    free,
                    dir,
                    archive: archive_path,
                    target,
                    entries: selected_entries,
                    overwrite,
                });
                return;
            }
        }
        self.begin_extract_or_ask(archive_path, target, selected_entries, overwrite);
    }

    /// True when the running window can show the overwrite dialog.
    fn has_main_window(&self) -> bool {
        matches!(self.mode, LaunchMode::Normal(_) | LaunchMode::AddToArchive { .. })
    }

    /// Number of selected files that already exist in the destination, with a few names.
    fn conflict_summary(
        &self,
        archive: &std::path::Path,
        target: &ExtractTarget,
        selected: &[String],
    ) -> Option<(usize, Vec<String>)> {
        let listing = self
            .listing
            .as_ref()
            .filter(|l| l.archive_path == archive)?;
        let dir = rustyrar_core::resolve_extract_destination(archive, target);
        let mut conflicts = 0usize;
        let mut sample = Vec::new();
        for entry in &listing.entries {
            if entry.is_dir {
                continue;
            }
            if !selected.is_empty() && !selected.contains(&entry.path) {
                continue;
            }
            let rel = entry.path.replace('/', std::path::MAIN_SEPARATOR_STR);
            if dir.join(rel).exists() {
                conflicts += 1;
                if sample.len() < 5 {
                    sample.push(entry.path.clone());
                }
            }
        }
        (conflicts > 0).then_some((conflicts, sample))
    }

    /// Asks before an extract replaces existing files. Other windows extract right away.
    fn begin_extract_or_ask(
        &mut self,
        archive_path: PathBuf,
        target: ExtractTarget,
        selected_entries: Vec<String>,
        overwrite: bool,
    ) {
        if self.has_main_window() {
            if let Some((conflicts, sample)) =
                self.conflict_summary(&archive_path, &target, &selected_entries)
            {
                self.overwrite_prompt = Some(OverwritePrompt {
                    conflicts,
                    sample,
                    archive: archive_path,
                    target,
                    entries: selected_entries,
                });
                return;
            }
        }
        self.begin_extract(archive_path, target, selected_entries, overwrite);
    }

    /// Starts the extract without the free space question.
    fn begin_extract(
        &mut self,
        archive_path: PathBuf,
        target: ExtractTarget,
        selected_entries: Vec<String>,
        overwrite: bool,
    ) {
        self.last_op = Some(PasswordRetry::Extract {
            archive: archive_path.clone(),
            target: target.clone(),
            entries: selected_entries.clone(),
            overwrite,
        });
        self.cancel = CancelToken::new();
        self.quick_close_at = None;
        let cancel = self.cancel.clone();
        let shared = self.shared.clone();
        let password = (!self.archive_password.is_empty()).then(|| self.archive_password.clone());
        let name_encoding = self.encoding_for(&archive_path);
        let lang = self.language;
        {
            let mut s = shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.files_done = 0;
            s.files_total = 0;
            s.bytes_done = 0;
            s.bytes_total = 0;
            s.speed_mb_s = 0.0;
            s.eta_ms = None;
            s.elapsed_ms = 0;
            s.current_file.clear();
            let name = archive_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            s.archive_name = name.clone();
            s.target_name = rustyrar_core::resolve_extract_destination(&archive_path, &target).display().to_string();
            s.status = i18n::trf(lang, "Extracting {}...", &[&name]);
        }
        thread::spawn(move || {
            let tracker = Self::make_tracker("extract", shared.clone());
            let opts = ExtractOptions {
                archive_path,
                target,
                password,
                selected_entries,
                overwrite,
                name_encoding,
            };
            let res = extract_archive(&opts, 0, &tracker, &cancel).map_err(|e| e.to_string());
            let mut s = shared.lock().unwrap();
            s.busy = false;
            s.done = true;
            s.had_error = res.is_err();
            if res.is_ok() {
                s.progress_pct = 100.0;
            }
            let unmarked = tracker.unmarked_files();
            let warning = unmarked_warning(lang, unmarked);
            s.has_warning = warning.is_some();
            s.status = match &res {
                Ok(_) if warning.is_some() => warning.unwrap_or_default(),
                Err(err) => add_warning(err.clone(), warning),
                Ok(sum) => i18n::trf(
                    lang,
                    "Extracted {} files ({}) in {}s",
                    &[
                        &sum.files_processed.to_string(),
                        &fmt_bytes(sum.bytes_processed),
                        &format!("{:.2}", sum.elapsed_ms as f64 / 1000.0),
                    ],
                ),
            };
            s.result = Some(OpResult::Extract(res, unmarked));
        });
    }

    #[cfg(windows)]
    fn start_drag_out(&mut self, archive_path: PathBuf) {
        // One drag at a time: a second request would replace the cancel token.
        if self.drag_out_active {
            return;
        }
        let entries: Vec<String> = if self.selected.is_empty() {
            self.listing.as_ref().map(|l| l.entries.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect()).unwrap_or_default()
        } else {
            self.selected.iter().cloned().collect()
        };
        if entries.is_empty() { return; }
        let temp_dir = std::env::temp_dir().join("RustyRAR").join("drag").join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let disk_paths: Vec<PathBuf> = match entries
            .iter()
            .map(|e| rustyrar_core::sanitize_extract_path(&temp_dir, e))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(paths) => paths,
            Err(err) => {
                self.toast = Some(format!("Could not prepare the drag: {err}"));
                return;
            }
        };

        self.cancel = CancelToken::new();
        self.drag_out_active = true;
        let cancel = self.cancel.clone();
        let shared = self.shared.clone();
        let password = if self.archive_password.is_empty() { None } else { Some(self.archive_password.clone()) };
        let name_encoding = self.encoding_for(&archive_path);
        // Zip bomb check.
        if let Some(ratio) = self.zip_bomb_ratio(&archive_path) {
            self.drag_out_active = false;
            let mut s = self.shared.lock().unwrap();
            s.status = format!("Possible zip bomb ({}:1). Drag aborted.", ratio);
            s.had_error = true;
            s.done = true;
            return;
        }
        let lang = self.language;
        {
            let mut s = shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.files_done = 0;
            s.files_total = 0;
            s.bytes_done = 0;
            s.bytes_total = 0;
            s.speed_mb_s = 0.0;
            s.eta_ms = None;
            s.elapsed_ms = 0;
            s.current_file.clear();
            s.status = "Preparing drag...".to_owned();
            s.drag_out_files = None;
        }
        thread::spawn(move || {
            let tracker = Self::make_tracker("extract", shared.clone());
            let opts = ExtractOptions {
                archive_path,
                target: ExtractTarget::Custom(temp_dir.clone()),
                password,
                selected_entries: entries,
                overwrite: true,
                name_encoding,
            };
            let res = extract_archive(&opts, 0, &tracker, &cancel);
            let ok = res.is_ok();
            let err_msg = res.err().map(|e| e.to_string());
            let mut s = shared.lock().unwrap();
            s.busy = false;
            s.done = true;
            s.had_error = !ok;
            if ok {
                s.progress_pct = 100.0;
                s.status = i18n::tr_ui(lang, "The files are ready.").to_owned();
                s.drag_out_files = Some(disk_paths);
            } else if let Some(e) = err_msg {
                s.status = e;
            }
        });
    }

    /// Starts the shell drag once the files are ready.
    ///
    /// This runs on the UI thread, because Windows ends a drag that starts
    /// without a held mouse button. If the user let go while the files were
    /// prepared, the files go to the clipboard instead.
    #[cfg(windows)]
    fn finish_drag_out(&mut self, ctx: &egui::Context) {
        if !self.drag_out_active {
            return;
        }
        let (busy, files, status) = {
            let s = self.shared.lock().unwrap();
            (s.busy, s.drag_out_files.clone(), s.status.clone())
        };
        if busy {
            ctx.request_repaint();
            return;
        }
        let holding = ctx.input(|i| i.pointer.primary_down());
        let inside = ctx.input(|i| i.pointer.interact_pos().is_some());
        // Wait until the pointer leaves the window before starting the drag.
        // Starting it inside would drop the files back into this app.
        if holding && inside {
            ctx.request_repaint();
            return;
        }
        self.drag_out_active = false;
        let Some(files) = files else {
            // The extraction failed. Its error is already in the status line.
            self.toast = Some(status);
            return;
        };
        let result = if holding {
            drag_out::do_drag(&files)
        } else {
            drag_out::copy_files(&files).map(|_| false)
        };
        match result {
            Ok(true) => self.toast = Some("Drag finished. Check the folder you dropped into.".to_owned()),
            Ok(false) if holding => self.toast = Some("Drag canceled: no drop target.".to_owned()),
            Ok(false) => {
                self.toast = Some("Files copied to the clipboard.".to_owned())
            }
            Err(err) => self.toast = Some(format!("Could not start the drag: {err}")),
        }
    }


    fn settings_file() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            return std::env::var_os("LOCALAPPDATA")
                .map(|b| PathBuf::from(b).join("RustyRAR").join("native_settings.json"));
        }
        #[cfg(not(windows))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                return Some(PathBuf::from(xdg).join("rustyrar").join("native_settings.json"));
            }
            return std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".config").join("rustyrar").join("native_settings.json"));
        }
    }

    fn load_settings() -> serde_json::Value {
        Self::settings_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|txt| serde_json::from_str::<serde_json::Value>(&txt).ok())
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
    }

    /// Writes one key and keeps every other saved setting.
    fn save_setting(key: &str, value: serde_json::Value) {
        if let Some(p) = Self::settings_file() {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut obj = Self::load_settings();
            if let Some(map) = obj.as_object_mut() {
                map.insert(key.to_owned(), value);
            }
            if let Ok(s) = serde_json::to_string_pretty(&obj) {
                let _ = std::fs::write(p, s);
            }
        }
    }

    fn load_rar_exe_path() -> Option<String> {
        Self::load_settings()
            .get("rar_exe_path")
            .and_then(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_owned())
    }

    fn save_rar_exe_path(path: &str) {
        Self::save_setting("rar_exe_path", serde_json::json!(path.trim()));
    }

    fn load_favourites() -> Vec<PathBuf> {
        Self::load_settings()
            .get("favourites")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn save_favourites(paths: &[PathBuf]) {
        let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        Self::save_setting("favourites", serde_json::json!(list));
    }

    fn load_language() -> Language {
        Self::load_settings()
            .get("language")
            .and_then(|s| s.as_str())
            .and_then(Language::from_code)
            .unwrap_or_else(Language::detect)
    }

    fn load_quick_close_delay() -> u64 {
        Self::load_settings()
            .get("quick_close_delay_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(3)
    }

    fn save_quick_close_delay(secs: u64) {
        Self::save_setting("quick_close_delay_secs", serde_json::json!(secs));
    }

    fn save_language(lang: Language) {
        Self::save_setting("language", serde_json::json!(lang.code()));
    }

    /// Writes the Explorer menu again in the new language, if the menu is on.
    fn relabel_context_menu(app: &Self) {
        #[cfg(windows)]
        if app.ctx_menu_enabled {
            let rar = app.rar_exe_path.trim();
            let rar = (!rar.is_empty()).then_some(rar);
            let _ = context_menu::set_enabled(true, app.language, rar);
        }
    }

    fn load_theme() -> ThemeMode {
        match Self::load_settings().get("theme").and_then(|s| s.as_str()) {
            Some("light") => ThemeMode::Light,
            Some("system") => ThemeMode::System,
            _ => ThemeMode::Dark,
        }
    }

    fn save_theme(theme: ThemeMode) {
        let code = match theme {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
            ThemeMode::System => "system",
        };
        Self::save_setting("theme", serde_json::json!(code));
    }

    fn detect_rar_exe() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            for cand in [
                r"C:\Program Files\WinRAR\Rar.exe",
                r"C:\Program Files (x86)\WinRAR\Rar.exe",
            ] {
                let p = PathBuf::from(cand);
                if p.is_file() {
                    return Some(p);
                }
            }
            use std::os::windows::process::CommandExt;
            if let Ok(out) = std::process::Command::new("where.exe")
                .arg("rar.exe")
                .creation_flags(0x0800_0000)
                .output()
            {
                if out.status.success() {
                    if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                        let p = PathBuf::from(line.trim());
                        if p.is_file() {
                            return Some(p);
                        }
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            if let Ok(out) = std::process::Command::new("which").arg("rar").output() {
                if out.status.success() {
                    if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                        let p = PathBuf::from(line.trim());
                        if p.is_file() {
                            return Some(p);
                        }
                    }
                }
            }
        }
        None
    }

    fn create_rar_external(
        lang: Language,
        rar_exe: &std::path::Path,
        inputs: &[PathBuf],
        output_path: &std::path::Path,
        level: CompressionLevel,
        password: Option<&str>,
        volume_size: Option<u64>,
    ) -> Result<OperationSummary, String> {
        let started = std::time::Instant::now();
        let m_flag = match level {
            CompressionLevel::Store => "-m0",
            CompressionLevel::Fast => "-m1",
            CompressionLevel::Normal => "-m3",
            CompressionLevel::Maximum => "-m5",
        };
        let mut cmd = std::process::Command::new(rar_exe);
        cmd.args(["a", "-r", "-ep1", "-y", m_flag]);
        if let Some(vol_bytes) = volume_size {
            cmd.arg(format!("-v{vol_bytes}b"));
        }
        if let Some(pw) = password.filter(|s| !s.is_empty()) {
            cmd.arg(format!("-p{pw}"));
        }
        cmd.arg(output_path);
        for inp in inputs {
            cmd.arg(inp);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd
            .output()
            .map_err(|e| i18n::trf(lang, "Failed to launch Rar.exe: {}", &[&e.to_string()]))?;
        if !out.status.success() {
            let err_txt = String::from_utf8_lossy(&out.stderr);
            let std_txt = String::from_utf8_lossy(&out.stdout);
            let detail = if !err_txt.trim().is_empty() {
                err_txt.trim()
            } else {
                std_txt.trim()
            };
            return Err(i18n::trf(
                lang,
                "Rar.exe failed (exit {}): {}",
                &[
                    &out.status.code().unwrap_or(-1).to_string(),
                    detail.lines().last().unwrap_or(i18n::tr(lang, "unknown error")),
                ],
            ));
        }
        let resolved_out = if volume_size.is_some() && !output_path.is_file() {
            let parent = output_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let stem = output_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("archive");
            [
                format!("{stem}.part1.rar"),
                format!("{stem}.part01.rar"),
                format!("{stem}.part001.rar"),
                format!("{stem}.part0001.rar"),
            ]
            .into_iter()
            .map(|n| parent.join(n))
            .find(|p| p.is_file())
            .unwrap_or_else(|| output_path.to_path_buf())
        } else {
            output_path.to_path_buf()
        };
        let (final_path, bytes, volume_count) = match rustyrar_core::resolve_volume_set(&resolved_out) {
            Ok(set) => (set.first_volume, set.total_size, set.volumes.len()),
            Err(_) => (
                resolved_out.clone(),
                std::fs::metadata(&resolved_out).map(|m| m.len()).unwrap_or(0),
                1,
            ),
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let secs = (elapsed_ms as f64 / 1000.0).max(0.001);
        Ok(OperationSummary {
            output_path: final_path,
            format: ArchiveFormat::Rar,
            files_processed: inputs.len() as u64,
            bytes_processed: bytes,
            elapsed_ms,
            average_speed_mb_s: (bytes as f64 / (1024.0 * 1024.0)) / secs,
            volume_count,
            skipped: Vec::new(),
            unmarked_files: 0,
        })
    }

    fn start_create_direct(
        &mut self,
        inputs: Vec<PathBuf>,
        output_path: PathBuf,
        format: ArchiveFormat,
        level: CompressionLevel,
        password: Option<String>,
        volume_size: Option<u64>,
        delete_source: bool,
        test_after: bool,
    ) {
        self.cancel = CancelToken::new();
        self.quick_close_at = None;
        let cancel = self.cancel.clone();
        let shared = self.shared.clone();
        let rar_exe = (!self.rar_exe_path.trim().is_empty())
            .then(|| PathBuf::from(self.rar_exe_path.trim()));
        let lang = self.language;
        {
            let mut s = shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.files_done = 0;
            s.files_total = 0;
            s.bytes_done = 0;
            s.bytes_total = 0;
            s.speed_mb_s = 0.0;
            s.eta_ms = None;
            s.elapsed_ms = 0;
            s.current_file.clear();
            let name = output_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            s.archive_name = name.clone();
            s.target_name = output_path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            s.status = i18n::trf(lang, "Creating {}...", &[&name]);
        }
        thread::spawn(move || {
            let password_for_test = password.clone();
            let is_split = volume_size.is_some();
            let to_delete = delete_source
                .then(|| Sources::record(&inputs, &output_path, format, is_split, &cancel))
                .transpose();
            let (to_delete, refused) = match to_delete {
                Ok(sources) => (sources, None),
                Err(message) => (None, Some(message)),
            };
            let res = if let Some(message) = refused {
                Err(message)
            } else if format == ArchiveFormat::Rar {
                match rar_exe {
                    Some(exe) if exe.is_file() => Self::create_rar_external(
                        lang,
                        &exe,
                        &inputs,
                        &output_path,
                        level,
                        password.as_deref(),
                        volume_size,
                    ),
                    _ => Err(i18n::tr(lang, "External Rar.exe not configured. Set its path in Settings.").to_owned()),
                }
            } else {
                let tracker = Self::make_tracker("create", shared.clone());
                let opts = CreateOptions {
                    inputs,
                    output_path,
                    format,
                    level,
                    password,
                    threads: 0,
                    volume_size,
                    overwrite: true,
                };
                create_archive(&opts, &tracker, &cancel).map_err(|e| e.to_string())
            };
            // Check the new archive before the source is removed, when asked.
            let res = match (res, test_after) {
                (Ok(sum), true) => {
                    let tracker = ProgressTracker::noop("verify");
                    match test_archive(
                        &sum.output_path,
                        password_for_test.as_deref(),
                        &tracker,
                        &cancel,
                    ) {
                        Ok(_) => Ok(sum),
                        Err(e) => Err(i18n::trf(lang, "Archive test failed: {}", &[&e.to_string()])),
                    }
                }
                (other, _) => other,
            };
            // The source goes away only after the archive is complete, and has all of it.
            let res = match (res, to_delete) {
                (Ok(sum), Some(sources)) => {
                    Self::delete_sources(&sources, &sum, &cancel, lang).map(|()| sum)
                }
                (other, _) => other,
            };
            let mut s = shared.lock().unwrap();
            s.busy = false;
            s.done = true;
            s.had_error = res.is_err();
            if res.is_ok() {
                s.progress_pct = 100.0;
            }
            let warning = res.as_ref().ok().and_then(|sum| skipped_warning(&sum.skipped));
            s.has_warning = warning.is_some();
            s.status = match &res {
                Ok(_) if warning.is_some() => warning.unwrap_or_default(),
                Ok(sum) => i18n::trf(
                    lang,
                    "Created {} ({} files, {}) in {}s",
                    &[
                        &sum.output_path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                        &sum.files_processed.to_string(),
                        &fmt_bytes(sum.bytes_processed),
                        &format!("{:.2}", sum.elapsed_ms as f64 / 1000.0),
                    ],
                ),
                Err(err) => err.clone(),
            };
            s.result = Some(OpResult::Create(res));
        });
    }

    /// Removes the source files and folders of a finished "compress and delete" job.
    /// A job that is cancelled by then keeps them all, and so does one with notes: then something
    /// is not in the archive, or not as it is on the disk.
    fn delete_sources(
        sources: &Sources,
        sum: &OperationSummary,
        cancel: &CancelToken,
        lang: Language,
    ) -> Result<(), String> {
        let mut notes = sum.skipped.clone();
        if !cancel.is_cancelled() {
            notes.extend(sources.reasons_to_keep(sum, cancel));
        }
        if let Some(message) = source_kept(&notes, cancel, lang) {
            return Err(message);
        }
        sources.delete().map_err(|stopped| {
            let start = if stopped.deleted_some { DELETE_STOPPED } else { i18n::tr(lang, DELETE_FAILED) };
            format!("{start}: {}", stopped.reason)
        })
    }

    /// Saves a copy of the open ZIP archive with UTF-8 names, then opens the copy.
    fn start_utf8_copy(&mut self, archive_path: PathBuf, output: PathBuf) {
        self.cancel = CancelToken::new();
        let cancel = self.cancel.clone();
        let shared = self.shared.clone();
        let encoding = self.name_encoding;
        {
            let mut s = shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.current_file.clear();
            s.status = i18n::tr_ui(self.language, "Saving a copy with UTF-8 names...").to_owned();
        }
        thread::spawn(move || {
            let tracker = Self::make_tracker("copy", shared.clone());
            let res = rustyrar_core::save_with_utf8_names(&archive_path, &output, encoding, true, &tracker, &cancel)
                .map_err(|e| e.to_string());
            let mut s = shared.lock().unwrap();
            s.busy = false;
            s.done = true;
            s.had_error = res.is_err();
            s.result = Some(OpResult::Create(res));
        });
    }

    fn start_test(&mut self, archive_path: PathBuf) {
        self.last_op = Some(PasswordRetry::Test(archive_path.clone()));
        self.cancel = CancelToken::new();
        self.quick_close_at = None;
        let cancel = self.cancel.clone();
        let shared = self.shared.clone();
        let password = (!self.archive_password.is_empty()).then(|| self.archive_password.clone());
        let lang = self.language;
        {
            let mut s = shared.lock().unwrap();
            s.busy = true;
            s.done = false;
            s.had_error = false;
            s.progress_pct = 0.0;
            s.files_done = 0;
            s.files_total = 0;
            s.bytes_done = 0;
            s.bytes_total = 0;
            s.speed_mb_s = 0.0;
            s.eta_ms = None;
            s.elapsed_ms = 0;
            s.current_file.clear();
            let name = archive_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            s.archive_name = name;
            s.target_name.clear();
            s.status = i18n::tr_ui(lang, "Testing archive integrity...").to_owned();
        }
        thread::spawn(move || {
            let tracker = Self::make_tracker("test", shared.clone());
            let res = test_archive(&archive_path, password.as_deref(), &tracker, &cancel)
                .map_err(|e| e.to_string());
            let mut s = shared.lock().unwrap();
            s.busy = false;
            s.done = true;
            s.had_error = res.is_err();
            if res.is_ok() {
                s.progress_pct = 100.0;
            }
            s.status = match &res {
                Ok(sum) => i18n::trf(
                    lang,
                    "Integrity OK: {} files verified ({})",
                    &[&sum.files_tested.to_string(), &fmt_bytes(sum.bytes_verified)],
                ),
                Err(err) => err.clone(),
            };
            s.result = Some(OpResult::Test(res));
        });
    }

    #[cfg(windows)]
    fn trigger_update_check(&mut self, ctx: egui::Context) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_error = None;
        let shared = self.shared.clone();
        thread::spawn(move || {
            let res = updater::check_for_update();
            let mut s = shared.lock().unwrap();
            s.result = Some(OpResult::Update(res));
            ctx.request_repaint();
        });
    }

    fn poll_shared(&mut self) {
        let taken = {
            let mut s = self.shared.lock().unwrap();
            s.result.take()
        };
        if let Some(res) = taken {
            match res {
                OpResult::Extract(Err(_), _) | OpResult::Create(Err(_)) | OpResult::Test(Err(_))
                    if self.cancel.is_cancelled() =>
                {
                    // A cancel can arrive when the archive is already complete.
                    let kept = i18n::tr_ui(self.language, SOURCE_KEPT);
                    let mut warning = None;
                    let msg = match res {
                        OpResult::Create(Err(e)) if e == kept || stays_visible(&e, self.language) => e,
                        OpResult::Extract(_, unmarked) => {
                            warning = unmarked_warning(self.language, unmarked);
                            add_warning(i18n::tr_ui(self.language, "Operation cancelled").to_owned(), warning.clone())
                        }
                        _ => i18n::tr_ui(self.language, "Operation cancelled").to_owned(),
                    };
                    self.shared.lock().unwrap().status = msg.clone();
                    // A toast is green, so a warning goes to the error line.
                    self.last_error = warning.is_some().then(|| msg.clone());
                    self.toast = Some(msg);
                }
                OpResult::Extract(Ok(sum), unmarked) => {
                    self.toast = Some(i18n::trf(
                        self.language,
                        "Extracted {} files ({}) in {}s",
                        &[
                            &sum.files_processed.to_string(),
                            &fmt_bytes(sum.bytes_processed),
                            &format!("{:.2}", sum.elapsed_ms as f64 / 1000.0),
                        ],
                    ));
                    self.last_error = unmarked_warning(self.language, unmarked);
                }
                OpResult::Extract(Err(e), unmarked) => {
                    let retry = self.last_op.take();
                    self.handle_op_error(e, retry);
                    let warning = unmarked_warning(self.language, unmarked);
                    self.last_error = match self.last_error.take() {
                        Some(e) => Some(add_warning(e, warning)),
                        None => warning,
                    };
                }
                OpResult::Test(Err(e)) => {
                    let retry = self.last_op.take();
                    self.handle_op_error(e, retry);
                }
                OpResult::Create(Ok(sum)) => {
                    self.toast = Some(i18n::trf(
                        self.language,
                        "Created {} ({})",
                        &[
                            &sum.output_path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy(),
                            &fmt_bytes(sum.bytes_processed),
                        ],
                    ));
                    self.close_create();
                    self.open_archive(sum.output_path);
                    self.creation_notes = skipped_warning(&sum.skipped);
                }
                OpResult::Create(Err(e)) => self.last_error = Some(e),
                OpResult::Test(Ok(sum)) => {
                    self.toast = Some(i18n::trf(
                        self.language,
                        "Integrity OK: {} files verified ({})",
                        &[&sum.files_tested.to_string(), &fmt_bytes(sum.bytes_verified)],
                    ));
                    self.last_error = None;
                }
                #[cfg(windows)]
                OpResult::Update(Ok(info)) => {
                    self.update_checking = false;
                    self.update_available_dot = info.update_available;
                    self.update_info = Some(info);
                }
                #[cfg(windows)]
                OpResult::Update(Err(e)) => {
                    self.update_checking = false;
                    self.update_error = Some(e);
                }
            }
        }
    }

    fn poll_preview(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.preview_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.preview_loading = false;
                    // An encrypted entry asks for the password instead of showing
                    // a failed preview.
                    if let Err(e) = &res {
                        if let Some(wrong) = password_issue(e) {
                            if let Some(l) = &self.listing {
                                let archive = l.archive_path.clone();
                                self.password_prompt = Some(PasswordPrompt {
                                    retry: PasswordRetry::Preview { archive },
                                    wrong,
                                    input: String::new(),
                                    visible: false,
                                    focused: false,
                                });
                            }
                            self.preview_result = None;
                            return;
                        }
                    }
                    if let Ok(PreviewContent::Image { base64_data, .. }) = &res {
                        if let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, base64_data) {
                            if let Ok(img) = image::load_from_memory(&bytes) {
                                let rgba = img.to_rgba8();
                                let size = [rgba.width() as usize, rgba.height() as usize];
                                let ci = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                                self.preview_texture = Some(ctx.load_texture("preview", ci, egui::TextureOptions::LINEAR));
                            }
                        }
                    }
                    self.preview_result = Some(res);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.preview_rx = Some(rx);
                }
                Err(_) => {
                    self.preview_loading = false;
                }
            }
        }
        let single = if self.selected.len() == 1 {
            self.selected.iter().next().cloned()
        } else {
            None
        };
        if single != self.preview_path {
            self.preview_path = single.clone();
            self.preview_result = None;
            self.preview_texture = None;
            if let Some(path) = single {
                if let Some(l) = &self.listing {
                    let archive_path = l.archive_path.clone();
                    let password = if self.archive_password.is_empty() { None } else { Some(self.archive_password.clone()) };
                    let encoding = self.name_encoding;
                    self.preview_loading = true;
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.preview_rx = Some(rx);
                    thread::spawn(move || {
                        let res = rustyrar_core::preview_entry_with(&archive_path, &path, password.as_deref(), encoding)
                            .map_err(|e| e.to_string());
                        let _ = tx.send(res);
                    });
                }
            } else {
                self.preview_loading = false;
            }
        }
    }

    /// Progress window opened from the Explorer menu.
    fn draw_quick_mode(&mut self, ctx: &egui::Context) {
        mica::resize_edges(ctx);
        let (busy, status, done, had_error, has_warning, pct, cur_file, stats, summary) = {
            let s = self.shared.lock().unwrap();
            let summary = match &s.result {
                Some(OpResult::Extract(Ok(os), _)) => Some((os.bytes_processed, os.elapsed_ms, os.average_speed_mb_s, os.output_path.clone())),
                Some(OpResult::Create(Ok(os))) => Some((os.bytes_processed, os.elapsed_ms, os.average_speed_mb_s, os.output_path.clone())),
                Some(OpResult::Test(Ok(ts))) => Some((ts.bytes_verified, ts.elapsed_ms, 0.0, ts.archive_path.clone())),
                _ => None,
            };
            (
                s.busy,
                s.status.clone(),
                s.done,
                s.had_error,
                s.has_warning,
                s.progress_pct,
                s.current_file.clone(),
                QuickStats {
                    elapsed_ms: s.elapsed_ms,
                    eta_ms: s.eta_ms,
                    speed_mb_s: s.speed_mb_s,
                    files: (s.files_done, s.files_total),
                    bytes: (s.bytes_done, s.bytes_total),
                },
                summary,
            )
        };
        let lang = self.language;
        let asking = self.password_prompt.is_some();
        let cancelled = self.cancel.is_cancelled();
        let failed = had_error && !asking && (!cancelled || stays_visible(&status, lang));
        let paused = busy && self.cancel.is_paused();

        // Close by itself after a success. On an error, a warning or a cancel the window stays open,
        // so the message can be read. The delay (and whether this happens at all) is configurable
        // in Settings ("Close when done").
        let mut closes_in: Option<u64> = None;
        let delay = self.quick_close_delay_secs;
        if delay > 0 && done && !had_error && !has_warning {
            let started = *self
                .quick_close_at
                .get_or_insert_with(std::time::Instant::now);
            let left = std::time::Duration::from_secs(delay)
                .saturating_sub(started.elapsed());
            if left.is_zero() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            closes_in = Some(left.as_secs() + 1);
        } else {
            self.quick_close_at = None;
        }

        let (archive, folder, heading) = match &self.mode {
            LaunchMode::QuickExtract { archive, target } => (
                archive,
                Some(rustyrar_core::resolve_extract_destination(archive, target)),
                "RustyRAR — Extracting",
            ),
            LaunchMode::QuickCreate { output, .. } => (
                output,
                output.parent().map(ToOwned::to_owned),
                "RustyRAR — Creating Archive",
            ),
            LaunchMode::QuickTest { archive } => (archive, None, "RustyRAR — Testing"),
            LaunchMode::Normal(_) | LaunchMode::AddToArchive { .. } => return,
        };
        // Rar.exe writes .rar archives on its own and cannot be paused from here. A job that deletes
        // the source cannot be paused either: a file changed during the pause would keep all of it.
        let can_pause = !matches!(&self.mode, LaunchMode::QuickCreate { output, delete_source, .. }
            if *delete_source
                || rustyrar_core::detect_by_extension(output).is_ok_and(|f| f == ArchiveFormat::Rar));
        let archive_name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let frac = if done && !had_error { 1.0 } else { (pct / 100.0).clamp(0.0, 1.0) };
        let heading = i18n::tr_ui(lang, if asking { "Password required" } else { heading });
        let title = if busy {
            format!("{:.0}% — {archive_name}", frac * 100.0)
        } else {
            format!("{archive_name} — {APP_TITLE}")
        };
        if title != self.quick_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.quick_title = title;
        }

        let p = self.palette();
        let fill = ctx.style().visuals.panel_fill;
        // `Some(true)` accepts the password, `Some(false)` cancels.
        let mut answer: Option<bool> = None;

        if mica::CUSTOM_FRAME {
            egui::TopBottomPanel::top("quick_title")
                .exact_height(36.0)
                .frame(Frame::none().fill(fill))
                .show_separator_line(false)
                .show(ctx, |ui| {
                    let rect = ui.max_rect();
                    mica::drag_zone(ui, rect, true);
                    let text = Rect::from_min_max(rect.min + vec2(20.0, 0.0), rect.max - vec2(146.0, 0.0));
                    mica::text_in(ui, text, heading, FontId::proportional(12.0), p.sub, Align2::LEFT_CENTER);
                    mica::caption_buttons(ui, &p, lang, mica::QUICK_CAPTION);
                });
        }

        egui::TopBottomPanel::bottom("quick_buttons")
            .exact_height(62.0)
            .frame(Frame::none().fill(fill))
            .show_separator_line(false)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let round = Rounding { sw: 8.0, se: 8.0, ..Rounding::ZERO };
                ui.painter().rect_filled(rect, round, p.footer);
                ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0_f32, p.line));
                let inner = rect.shrink2(vec2(20.0, 14.0));
                let mut ui = ui.new_child(
                    UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)),
                );
                const W: f32 = 112.0;
                let cancel = i18n::tr_ui(lang, "Cancel");
                if asking {
                    if mica::button(&mut ui, &p, cancel, None, Kind::Normal, true, W).clicked() {
                        answer = Some(false);
                    }
                    if mica::button(&mut ui, &p, i18n::tr_ui(lang, "OK"), None, Kind::Primary, true, W).clicked() {
                        answer = Some(true);
                    }
                } else if busy {
                    if mica::button(&mut ui, &p, cancel, None, Kind::Normal, true, W).clicked() {
                        self.cancel.cancel();
                    }
                    let label = i18n::tr_ui(lang, if paused { "Resume" } else { "Pause" });
                    if mica::button(&mut ui, &p, label, None, Kind::Primary, can_pause, W).clicked() {
                        self.cancel.set_paused(!paused);
                    }
                    if mica::button(&mut ui, &p, i18n::tr_ui(lang, "Background"), None, Kind::Normal, true, W).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                } else {
                    let close = i18n::tr_ui(lang, "Close");
                    if mica::button(&mut ui, &p, close, None, Kind::Normal, true, W).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if let Some(left) = closes_in {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let text = i18n::trf(lang, "Closes in {}s", &[&left.to_string()]);
                            ui.label(RichText::new(text).size(13.0).color(p.sub));
                        });
                    }
                }
            });

        let top = if mica::CUSTOM_FRAME { 4.0 } else { 16.0 };
        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(fill)
                    .inner_margin(Margin { left: 20.0, right: 20.0, top, bottom: 0.0 }),
            )
            .show(ctx, |ui| {
                // Archive, destination and percentage
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
                if let Some(tex) = &self.logo_tex {
                    let logo = Rect::from_min_size(head.min + vec2(0.0, 1.0), Vec2::splat(44.0));
                    egui::Image::new((tex.id(), logo.size())).paint_at(ui, logo);
                }
                let mut right = head.right();
                if !asking && !failed {
                    let unit = Rect::from_min_max(pos2(right - 20.0, head.top()), head.max - vec2(0.0, 6.0));
                    mica::text_in(ui, unit, "%", mica::semibold(18.0), p.sub, Align2::RIGHT_BOTTOM);
                    let number =
                        Rect::from_min_max(pos2(right - 100.0, head.top()), pos2(right - 21.0, head.bottom()));
                    let value = format!("{:.0}", frac * 100.0);
                    let used =
                        mica::text_in(ui, number, &value, mica::semibold(32.0), p.text, Align2::RIGHT_CENTER);
                    right = number.right() - used - 14.0;
                }
                let name = Rect::from_min_max(head.min + vec2(58.0, 0.0), pos2(right, head.top() + 27.0));
                mica::text_in(ui, name, &archive_name, mica::semibold(19.0), p.text, Align2::LEFT_CENTER);
                let sub = Rect::from_min_max(pos2(name.left(), name.bottom()), pos2(right, head.bottom()));
                let place = match &folder {
                    Some(f) => i18n::trf(lang, "Output: {}", &[&f.display().to_string()]),
                    None => archive.parent().map(|f| f.display().to_string()).unwrap_or_default(),
                };
                mica::text_in(ui, sub, &place, FontId::proportional(13.0), p.sub, Align2::LEFT_CENTER);
                ui.add_space(8.0);

                if let Some(prompt) = &mut self.password_prompt {
                    if Self::password_fields(ui, &p, lang, prompt) {
                        answer = Some(true);
                    }
                } else if failed || has_warning {
                    Frame::none()
                        .fill(p.error_fill)
                        .rounding(Rounding::same(7.0))
                        .stroke(Stroke::new(1.0_f32, p.error.gamma_multiply(0.35)))
                        .inner_margin(Margin::symmetric(14.0, 12.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                                mica::icon(ui.painter(), r.center(), 18.0, Icon::Warn, p.error);
                                ScrollArea::vertical().max_height(70.0).show(ui, |ui| {
                                    ui.add(egui::Label::new(rtl::display(status.as_str()).into_owned()).wrap());
                                });
                            });
                        });
                } else {
                    let color = if paused || cancelled { p.sub } else { ACCENT };
                    progress_bar(ui, &p, ui.available_width(), frac, color);
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                    let (text, color) = if paused {
                        (i18n::tr_ui(lang, "Paused"), p.sub)
                    } else if busy {
                        (cur_file.clone(), p.text)
                    } else if cancelled {
                        (status.clone(), p.text)
                    } else {
                        (status.clone(), p.ok)
                    };
                    mica::text_in(ui, line, text, FontId::proportional(13.0), color, Align2::LEFT_CENTER);
                    ui.add_space(4.0);
                    if busy {
                        stats.draw(ui, &p, lang, paused);
                    } else if done && !had_error && !has_warning {
                        // Completion summary, mirroring OperationCenter.
                        if let Some((bytes, elapsed, speed, out)) = &summary {
                            let line = format!(
                                "Completed — {} at {:.1} MB/s in {}",
                                fmt_bytes(*bytes),
                                speed,
                                fmt_clock(*elapsed)
                            );
                            let (r1, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                            mica::text_in(ui, r1, &line, mica::semibold(13.0), p.ok, Align2::LEFT_CENTER);
                            let src_line = archive.display().to_string();
                            let (r2, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                            mica::text_in(ui, r2, &src_line, FontId::proportional(12.0), p.sub, Align2::LEFT_CENTER);
                            let out_line = format!("Output: {}", out.display());
                            let (r3, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                            mica::text_in(ui, r3, &out_line, FontId::proportional(12.0), p.sub, Align2::LEFT_CENTER);
                        }
                    }
                }
            });
        mica::outline(ctx, &p, self.backdrop);

        if asking && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.accept_password();
                ctx.request_repaint();
            }
            Some(false) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            None => {}
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        } else if closes_in.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn smart_extract_target(listing: &ArchiveListing) -> ExtractTarget {
        let mut top = std::collections::HashSet::new();
        for e in &listing.entries {
            let clean = e.path.trim_start_matches(['/', '\\']);
            if let Some(first) = clean.split(['/', '\\']).find(|s| !s.is_empty()) {
                top.insert(first.to_owned());
            }
        }
        if top.len() <= 1 {
            ExtractTarget::Here
        } else {
            ExtractTarget::ToFolder
        }
    }

    fn go_to_dir(&mut self, dir: String) {
        self.current_dir = dir;
        self.path_input = self.current_dir.clone();
        self.selected.clear();
        self.select_anchor = None;
    }

    fn set_theme(&mut self, theme: ThemeMode) {
        self.theme = theme;
        Self::save_theme(theme);
    }

    /// Runs a command from the toolbar, the menus or the details panel.
    /// Every extract command uses the selected rows, or the whole archive if there are none.
    fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        let lang = self.language;
        let archive = self.listing.as_ref().map(|l| l.archive_path.clone());
        match (action, archive) {
            (Action::Add, _) => self.show_create = true,
            (Action::Open, _) => {
                if let Some(p) = dialogs::open_archive_dialog(lang) {
                    self.open_archive(p);
                }
            }
            (Action::ExtractHere, Some(a)) => {
                self.start_extract(a, ExtractTarget::Here, self.selection_for_extract(), true);
            }
            (Action::ExtractFolder, Some(a)) => {
                self.start_extract(a, ExtractTarget::ToFolder, self.selection_for_extract(), true);
            }
            (Action::ExtractTo, Some(a)) => {
                self.extract_dest = a
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.extract_overwrite = true;
                self.extract_new_folder = false;
                self.extract_archive = Some(a);
                self.show_extract = true;
            }
            (Action::Smart, Some(a)) => {
                if let Some(target) = self.listing.as_ref().map(Self::smart_extract_target) {
                    let place = match target {
                        ExtractTarget::Here => "Here (single root item)",
                        ExtractTarget::ToFolder => "New subfolder (multiple items)",
                        ExtractTarget::Custom(_) => "Custom",
                    };
                    self.toast = Some(i18n::trf(lang, "Smart Extract → {}", &[i18n::tr(lang, place)]));
                    self.start_extract(a, target, self.selection_for_extract(), true);
                }
            }
            (Action::Test, Some(a)) => self.start_test(a),
            (Action::SetNameEncoding(encoding), Some(a)) => {
                self.read_archive(a, false, encoding);
            }
            (Action::SaveUtf8Copy, Some(a)) => {
                let stem = rustyrar_core::archive_folder_stem(&a);
                let name = format!("{stem} (UTF-8).zip");
                if let Some(out) = dialogs::save_archive_dialog(lang, a.parent(), &name, "zip") {
                    self.start_utf8_copy(a, out);
                }
            }
            (Action::Find, Some(_)) => ctx.memory_mut(|m| m.request_focus(Id::new(FILTER_ID))),
            (Action::Info, Some(_)) => self.show_details = !self.show_details,
            (Action::Settings, _) => self.show_settings = true,
            (Action::ClearView, _) => {
                self.listing = None;
                self.filter.clear();
                self.go_to_dir(String::new());
            }
            #[cfg(windows)]
            (Action::DragOut, Some(a)) => self.start_drag_out(a),
            _ => {}
        }
    }

    /// Right panel: facts about the open archive and the extract buttons.
    fn draw_details(&self, ui: &mut egui::Ui, p: &Palette, l: &ArchiveListing, ready: bool) -> Option<Action> {
        let lang = self.language;
        let mut action = None;
        let full = ui.available_width();
        if let Some(tex) = &self.logo_tex {
            ui.image((tex.id(), Vec2::splat(72.0)));
        }
        ui.add_space(4.0);
        let name = l.archive_path.file_name().unwrap_or_default().to_string_lossy();
        let name = rtl::display(&name).into_owned();
        let folder = l.archive_path.parent().map(|f| f.display().to_string()).unwrap_or_default();
        let folder = rtl::display(&folder).into_owned();
        ui.add(egui::Label::new(RichText::new(name).font(mica::semibold(19.0))).truncate());
        ui.add(egui::Label::new(RichText::new(folder).size(13.0).color(p.sub)).truncate());
        ui.add_space(12.0);
        // The same savings percentage as the "Ratio" column, for the whole archive.
        let ratio = if l.total_uncompressed > 0 {
            let packed = l.total_compressed as f64 / l.total_uncompressed as f64;
            format!("{:.1}%", (1.0 - packed) * 100.0)
        } else {
            "—".to_owned()
        };
        // The facts and the preview scroll; the buttons stay at the bottom.
        // This keeps the preview from hiding under the buttons in a short window.
        let reserve = 3.0 * 38.0 + 2.0 * 8.0 + 12.0 + 22.0;
        let body_h = (ui.available_height() - reserve).max(80.0);
        let mut facts = vec![
            ("Type", l.format_label.to_string()),
            ("Files", l.entry_count.to_string()),
            ("Folders", l.folder_count.to_string()),
            ("Size", fmt_bytes(l.total_uncompressed)),
            ("Packed", fmt_bytes(l.total_compressed)),
            ("Ratio", ratio),
        ];
        if !self.selected.is_empty() {
            facts.push(("Selected", self.selected.len().to_string()));
        }
        ui.allocate_ui_with_layout(vec2(full, body_h), Layout::top_down(Align::Min), |ui| {
            ScrollArea::vertical()
                .id_salt("details_body")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    for (label, value) in facts {
                        let (row, _) = ui.allocate_exact_size(vec2(full, 21.0), Sense::hover());
                        let font = FontId::proportional(13.0);
                        mica::text_in(ui, row, i18n::tr_ui(lang, label), font.clone(), p.sub, Align2::LEFT_CENTER);
                        mica::text_in(ui, row, &value, font, p.text, Align2::RIGHT_CENTER);
                    }

                    // Preview of the single selected entry, if any.
                    if self.selected.len() == 1 {
                        ui.add_space(8.0);
                        if self.preview_loading {
                            ui.label(RichText::new("Loading preview...").color(p.sub).size(12.0));
                        } else if let Some(res) = &self.preview_result {
                            match res {
                                Ok(PreviewContent::Text { text, truncated, .. }) => {
                                    ScrollArea::vertical().id_salt("preview_text").max_height(220.0).show(ui, |ui| {
                                        ui.label(RichText::new(text).font(FontId::monospace(11.0)).color(p.text));
                                    });
                                    if *truncated {
                                        ui.label(RichText::new("... (truncated)").color(p.sub).size(10.0));
                                    }
                                }
                                Ok(PreviewContent::Image { .. }) => {
                                    if let Some(tex) = &self.preview_texture {
                                        let size = tex.size_vec2();
                                        let scale = (full / size.x).min(220.0 / size.y).min(1.0);
                                        let img_size = size * scale;
                                        ui.image((tex.id(), img_size));
                                    }
                                }
                                Ok(PreviewContent::Binary { message, .. }) => {
                                    ui.label(RichText::new(message).color(p.sub).size(12.0));
                                }
                                Err(e) => {
                                    ui.label(RichText::new(format!("Preview failed: {e}")).color(Color32::from_rgb(220, 80, 80)).size(12.0));
                                }
                            }
                        }
                    }
                });
        });
        ui.add_space(8.0);
        // The space the extract needs, so it is clear before the work starts.
        let needed = if self.selected.is_empty() {
            l.total_uncompressed
        } else {
            l.entries
                .iter()
                .filter(|e| !e.is_dir && self.selected.contains(&e.path))
                .map(|e| e.size)
                .fold(0u64, u64::saturating_add)
        };
        let line = i18n::trf(lang, "Needs about {} of free space", &[&fmt_bytes(needed)]);
        ui.label(RichText::new(line).size(12.0).color(p.sub));
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for (label, icon, kind, act) in [
                ("Extract Here", Some(Icon::ExtractTo), Kind::Primary, Action::ExtractHere),
                ("Extract to Folder", None, Kind::Normal, Action::ExtractFolder),
                ("Extract To...", None, Kind::Normal, Action::ExtractTo),
            ] {
                if mica::button(ui, p, i18n::tr_ui(lang, label), icon, kind, ready, full).clicked() {
                    action = Some(act);
                }
            }
        });
        action
    }

    /// Up button and the path of the current folder inside the archive.
    fn draw_breadcrumbs(&mut self, ui: &mut egui::Ui, p: &Palette, l: &ArchiveListing) {
        let mut go: Option<String> = None;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
        let mut ui = ui.new_child(
            UiBuilder::new()
                .max_rect(row.shrink2(vec2(6.0, 4.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = 6.0;
        let can_up = !self.current_dir.is_empty();
        if mica::named_button(&mut ui, p, "", Some(Icon::Up), Kind::Subtle, can_up, 34.0, "..").clicked() {
            go = Some(parent_dir(&self.current_dir));
        }
        // Address bar: the archive name, then the folder inside it. The folder part is editable.
        let bar = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 34.0));
        ui.painter()
            .rect(bar, Rounding::same(6.0), p.field, Stroke::new(1.0_f32, p.line));
        let root = l
            .archive_path
            .file_name()
            .unwrap_or(l.archive_path.as_os_str())
            .to_string_lossy();
        let root = rtl::display(&root).into_owned();
        let root_galley = ui
            .painter()
            .layout_no_wrap(root, FontId::proportional(13.0), p.sub);
        let sep = " › ";
        let sep_galley = ui
            .painter()
            .layout_no_wrap(sep.to_owned(), FontId::proportional(13.0), p.sub);
        let top = bar.top() + (bar.height() - root_galley.size().y) / 2.0;
        let root_pos = pos2(bar.left() + 12.0, top);
        ui.painter().galley(root_pos, root_galley.clone(), p.sub);
        let sep_pos = pos2(root_pos.x + root_galley.size().x, top);
        ui.painter().galley(sep_pos, sep_galley.clone(), p.sub);
        let edit_left = sep_pos.x + sep_galley.size().x;
        let edit_rect = Rect::from_min_max(
            pos2(edit_left, bar.top() + 2.0),
            pos2(bar.right() - 10.0, bar.bottom() - 2.0),
        );
        if edit_rect.width() > 30.0 {
            let resp = ui
                .new_child(
                    UiBuilder::new()
                        .max_rect(edit_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                )
                .add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .frame(false)
                        .font(FontId::proportional(13.0))
                        .text_color(p.text)
                        .desired_width(edit_rect.width()),
                );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if let Some(dir) = resolve_inner_dir(&self.path_input, &l.entries) {
                    go = Some(dir);
                }
            }
        }
        ui.allocate_rect(bar, Sense::hover());
        if let Some(dir) = go {
            self.go_to_dir(dir);
        }
    }

    /// Encoding of the file names, for an archive that does not say it.
    fn draw_name_encoding(
        &self,
        ui: &mut egui::Ui,
        p: &Palette,
        used: NameEncoding,
        ready: bool,
    ) -> Option<Action> {
        let lang = self.language;
        let label = |encoding: NameEncoding| {
            let name = i18n::tr_ui(lang, encoding.label());
            if encoding == NameEncoding::Auto && self.name_encoding == NameEncoding::Auto {
                format!("{name} ({})", i18n::tr_ui(lang, used.label()))
            } else {
                name.to_owned()
            }
        };
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
        let mut ui = ui.new_child(
            UiBuilder::new()
                .max_rect(row.shrink2(vec2(12.0, 4.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        ui.add_enabled_ui(ready, |ui| {
            let mut action = None;
            let mut chosen = self.name_encoding;
            ui.label(RichText::new(i18n::tr_ui(lang, "File name encoding")).size(13.0).color(p.sub));
            egui::ComboBox::from_id_salt("name_encoding")
                .width(170.0)
                .height(360.0)
                .selected_text(label(chosen))
                .show_ui(ui, |ui| {
                    for encoding in NameEncoding::ALL {
                        ui.selectable_value(&mut chosen, encoding, label(encoding));
                    }
                });
            if chosen != self.name_encoding {
                action = Some(Action::SetNameEncoding(chosen));
            }
            let save = i18n::tr_ui(lang, "Save a copy with UTF-8 names");
            if mica::button(ui, p, save, None, Kind::Normal, ready, 0.0).clicked() {
                action = Some(Action::SaveUtf8Copy);
            }
            action
        })
        .inner
    }

    /// File list of the current folder. Only the visible rows are drawn, so it needs no limit.
    fn draw_entries(&mut self, ui: &mut egui::Ui, p: &Palette, l: &ArchiveListing, ready: bool) -> Option<Action> {
        const ROW: f32 = 34.0;
        // Name, share of the width, aligned to the right, narrowest table that shows it
        // WinRAR column order: Name, Size, Packed, Type, Modified, CRC, then
        // RustyRAR extras (Ratio, Method), with Attributes last.
        const COLS: [(&str, f32, bool, f32); 9] = [
            ("Name", 0.24, false, 0.0),
            ("Size", 0.10, true, 0.0),
            ("Packed", 0.10, true, 480.0),
            ("Type", 0.11, false, 560.0),
            ("Modified", 0.15, false, 0.0),
            ("CRC", 0.09, true, 720.0),
            ("Ratio", 0.07, true, 800.0),
            ("Method", 0.07, false, 900.0),
            ("Attributes", 0.07, false, 0.0),
        ];
        let lang = self.language;
        ui.spacing_mut().item_spacing.y = 0.0;
        self.draw_breadcrumbs(ui, p, l);
        let mut action = l.name_encoding.and_then(|used| self.draw_name_encoding(ui, p, used, ready));
        if self.disguised_names > 0 {
            let key = "File names with hidden direction marks: {}. Check the real file type before you open them.";
            let text = i18n::trf(lang, key, &[&self.disguised_names.to_string()]);
            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let mut cell = row.shrink2(vec2(12.0, 0.0));
            mica::icon(ui.painter(), cell.left_center() + vec2(8.0, 0.0), 16.0, Icon::Warn, p.error);
            cell.min.x += 26.0;
            mica::text_in(ui, cell, &text, FontId::proportional(13.0), p.error, Align2::LEFT_CENTER);
            resp.on_hover_text(text);
        }

        let filter_lower = self.filter.trim().to_lowercase();
        let show_up = filter_lower.is_empty() && !self.current_dir.is_empty();
        let rows = build_dir_view(&l.entries, &self.current_dir, &filter_lower);
        let mut navigate_to: Option<String> = None;

        let ctx = ui.ctx().clone();
        if !ctx.wants_keyboard_input() {
            if show_up && ctx.input(|i| i.key_pressed(egui::Key::Backspace)) {
                navigate_to = Some(parent_dir(&self.current_dir));
            }
            // Ctrl+A selects all visible rows; Up/Down move a single selection.
            let (select_all, down, up) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::A) && (i.modifiers.command || i.modifiers.ctrl),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowUp),
                )
            });
            if select_all {
                self.selected = rows.iter().map(|r| r.full_path.clone()).collect();
                self.select_anchor = rows.first().map(|r| r.full_path.clone());
            }
            if down {
                move_row_selection(&rows, 1, &mut self.selected, &mut self.select_anchor);
            }
            if up {
                move_row_selection(&rows, -1, &mut self.selected, &mut self.select_anchor);
            }
            // Ctrl+C puts the selected files on the clipboard. egui-winit turns
            // Ctrl+C into Event::Copy, so the key press alone never arrives.
            #[cfg(windows)]
            if !self.selected.is_empty()
                && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
            {
                action = Some(Action::DragOut);
            }
        }

        // A narrow table hides the columns that matter less.
        let width = ui.available_width();
        let share = |i: usize| if width >= COLS[i].3 { COLS[i].1 } else { 0.0 };
        let total: f32 = (0..COLS.len()).map(share).sum();
        let cells = |row: Rect| {
            let mut x = row.left();
            [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|i| {
                let w = row.width() * share(i) / total;
                let cell = Rect::from_min_size(pos2(x, row.top()), vec2(w, row.height()));
                x += w;
                cell.shrink2(vec2(12.0_f32.min(w / 2.0), 0.0))
            })
        };
        let align = |i: usize| if COLS[i].2 { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };

        let (head, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
        for (i, cell) in cells(head).into_iter().enumerate() {
            if share(i) > 0.0 {
                let label = i18n::tr_ui(lang, COLS[i].0);
                mica::text_in(ui, cell, label, FontId::proportional(12.0), p.sub, align(i));
            }
        }
        for y in [head.top(), head.bottom()] {
            ui.painter().hline(head.x_range(), y, Stroke::new(1.0_f32, p.line));
        }

        if rows.is_empty() && !show_up {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(i18n::tr_ui(lang, "Nothing to show")).color(p.sub));
            });
            return action;
        }
        let first = usize::from(show_up);
        let table_rect = ui.clip_rect();
        let mut row_rects: Vec<(egui::Rect, String)> = Vec::new();
        ScrollArea::vertical()
            .id_salt(("entries_scroll", &self.current_dir))
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, rows.len() + first, |ui, range| {
                for line in range {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
                    let row = line.checked_sub(first).map(|idx| (idx, &rows[idx]));
                    let is_sel = row.is_some_and(|(_, r)| self.selected.contains(&r.full_path));
                    let name = row.map_or("..".into(), |(_, r)| rustyrar_core::visible_name(&r.display_name));
                    let name = name.as_ref();
                    let display_name = || {
                        if row.is_some_and(|(_, r)| !r.is_dir) {
                            filename::display_filename(name)
                        } else {
                            rtl::display(name)
                        }
                    };
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_sel, name)
                    });
                    let back = rect.shrink2(vec2(4.0, 1.0));
                    if is_sel {
                        ui.painter().rect_filled(back, Rounding::same(5.0), p.selected);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(back, Rounding::same(5.0), p.button);
                    }

                    let (glyph, tint) = match row {
                        Some((_, r)) if !r.is_dir && r.encrypted => (Icon::Lock, p.icon),
                        Some((_, r)) if !r.is_dir => (Icon::File, p.sub),
                        _ => (Icon::Folder, p.icon),
                    };
                    let values = row.map(|(_, r)| Self::row_values(lang, r)).unwrap_or_default();
                    let mut cut = false;
                    for (i, mut cell) in cells(rect).into_iter().enumerate() {
                        if share(i) == 0.0 {
                            continue;
                        }
                        let font = FontId::proportional(13.0);
                        if i == 0 {
                            mica::icon(ui.painter(), cell.left_center() + vec2(8.0, 0.0), 16.0, glyph, tint);
                            cell.min.x += 26.0;
                            let used = mica::painted_text_in(ui, cell, display_name(), font, p.text, align(i));
                            cut = used > cell.width() - 10.0;
                        } else {
                            let color = if is_sel { p.text } else { p.sub };
                            mica::text_in(ui, cell, &values[i - 1], font, color, align(i));
                        }
                    }

                    let Some((idx, row)) = row else {
                        if resp.double_clicked() {
                            navigate_to = Some(parent_dir(&self.current_dir));
                        }
                        continue;
                    };
                    row_rects.push((rect, row.full_path.clone()));
                    if resp.clicked() || resp.secondary_clicked() {
                        let (shift, toggle) =
                            ui.input(|i| (i.modifiers.shift, i.modifiers.command || i.modifiers.ctrl));
                        // Right-click on a selected row keeps the whole selection.
                        if !(resp.secondary_clicked() && is_sel) {
                            apply_row_click(
                                &rows,
                                idx,
                                shift,
                                toggle,
                                &mut self.selected,
                                &mut self.select_anchor,
                            );
                        }
                    }
                    if row.is_dir && resp.double_clicked() {
                        navigate_to = Some(row.full_path.clone());
                    }
                    #[cfg(windows)]
                    if ready && resp.drag_started() {
                        if !self.selected.contains(&row.full_path) {
                            self.selected.clear();
                            self.selected.insert(row.full_path.clone());
                            self.select_anchor = Some(row.full_path.clone());
                        }
                        action = Some(Action::DragOut);
                    }
                    resp.context_menu(|ui| {
                        for (label, act) in
                            [("Extract Here", Action::ExtractHere), ("Extract To...", Action::ExtractTo)]
                        {
                            if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, label))).clicked() {
                                ui.close_menu();
                                action = Some(act);
                            }
                        }
                        #[cfg(windows)]
                        if ui
                            .add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Copy")))
                            .clicked()
                        {
                            ui.close_menu();
                            action = Some(Action::DragOut);
                        }
                    });
                    // The full name only matters when the column cuts it.
                    if cut {
                        resp.on_hover_text_at_pointer(display_name().into_owned());
                    }
                }
            });

        // Swipe selection: press the left button, drag over rows, and every row
        // under the box joins the selection. A drag may start on a row or on the
        // empty space below it.
        let (pressed, down, pointer) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        if pressed {
            if let Some(pos) = pointer {
                // A press on a row starts a file drag, not a selection box.
                let on_row = row_rects.iter().any(|(rect, _)| rect.contains(pos));
                if table_rect.contains(pos) && !on_row {
                    self.drag_start = Some(pos);
                    self.drag_base = self.selected.clone();
                }
            }
        }
        if let (Some(start), Some(pos)) = (self.drag_start, pointer) {
            if down {
                let box_rect = egui::Rect::from_two_pos(start, pos);
                if box_rect.width() > 3.0 || box_rect.height() > 3.0 {
                    let mut next = self.drag_base.clone();
                    for (rect, path) in &row_rects {
                        if rect.intersects(box_rect) {
                            next.insert(path.clone());
                        }
                    }
                    if next != self.selected {
                        self.selected = next;
                        self.select_anchor = row_rects
                            .iter()
                            .find(|(rect, _)| rect.intersects(box_rect))
                            .map(|(_, path)| path.clone());
                        ui.ctx().request_repaint();
                    }
                    ui.painter().rect_filled(
                        box_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(234, 113, 40, 40),
                    );
                    ui.painter().rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, ACCENT));
                }
            } else {
                self.drag_start = None;
            }
        }

        if let Some(dir) = navigate_to {
            self.go_to_dir(dir);
        }
        action
    }

    /// Text of every column after the name.
    fn row_values(lang: Language, row: &DisplayRow) -> [String; 8] {
        let kind = if row.is_dir {
            i18n::tr_ui(lang, "File folder").to_owned()
        } else {
            let base = row.display_name.rsplit('/').next().unwrap_or(&row.display_name);
            base.rsplit_once('.').map_or_else(
                || i18n::tr_ui(lang, "File").to_owned(),
                |(_, ext)| i18n::trf(lang, "{} File", &[&ext.to_ascii_uppercase()]),
            )
        };
        // Only flags the listing knows: folder and encryption. Other formats leave it empty.
        let attributes = match (row.is_dir, row.encrypted) {
            (true, true) => "D E",
            (true, false) => "D",
            (false, true) => "E",
            (false, false) => "",
        };
        [
            if row.is_dir { String::new() } else { fmt_bytes(row.size) },
            row.compressed_size.map(fmt_bytes).unwrap_or_default(),
            kind,
            row.modified
                .as_deref()
                .map(|m| m.chars().take(16).collect::<String>().replace('T', " "))
                .unwrap_or_default(),
            row.crc32.map(|c| format!("{c:08X}")).unwrap_or_default(),
            row.ratio.map(|r| format!("{r:.1}%")).unwrap_or_default(),
            row.method.clone().unwrap_or_default(),
            attributes.to_owned(),
        ]
    }

    fn draw_main_ui(&mut self, ctx: &egui::Context) {
        let busy = self.shared.lock().unwrap().busy;
        let ready = self.listing.is_some() && !busy;
        let p = self.palette();
        let fill = ctx.style().visuals.panel_fill;
        // A narrow window has no room for the details panel.
        let wide = ctx.screen_rect().width() >= 900.0;
        let has_listing = self.listing.is_some();
        let mut action: Option<Action> = None;
        mica::resize_edges(ctx);

        egui::TopBottomPanel::top("title_bar")
            .exact_height(48.0)
            .frame(Frame::none().fill(fill))
            .show_separator_line(false)
            .show(ctx, |ui| self.draw_title_bar(ui, &p));

        egui::TopBottomPanel::top("menu_bar")
            .exact_height(26.0)
            .frame(Frame::none().fill(fill).inner_margin(Margin { left: 6.0, right: 6.0, top: 2.0, bottom: 2.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                if let Some(a) = self.draw_menu_bar(ui, &p, busy, wide, has_listing) {
                    action = Some(a);
                }
            });

        egui::TopBottomPanel::top("toolbar")
            .exact_height(46.0)
            .frame(Frame::none().fill(fill).inner_margin(Margin { left: 12.0, right: 12.0, top: 2.0, bottom: 10.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                if let Some(a) = self.draw_toolbar(ui, &p, busy, wide) {
                    action = Some(a);
                }
            });

        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(34.0)
            .frame(Frame::none().fill(fill).inner_margin(Margin::symmetric(18.0, 0.0)))
            .show_separator_line(false)
            .show(ctx, |ui| self.draw_status_bar(ui, &p, busy));

        // Handle drag-and-drop archive opening. Files coming from our own drag-out
        // temp folder are ignored, so an in-app drop does not try to open the
        // extracted files as an archive.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        let drag_temp_root = std::env::temp_dir().join("RustyRAR").join("drag");
        if let Some(first) = dropped.first() {
            let is_own_drag = first.starts_with(&drag_temp_root) || self.drag_out_active;
            if !is_own_drag {
                // Read the dropped archive in a background thread, then extract it into its
                // own folder. The window keeps drawing and the progress box shows the work.
                self.open_archive_with(first.clone(), true);
            }
        }

        // Taken out while drawing, so it is not cloned on every frame.
        let listing = self.listing.take();
        let card = Frame::none()
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.line))
            .rounding(Rounding::same(8.0));

        if let Some(l) = listing.as_ref().filter(|_| self.show_details && wide) {
            egui::SidePanel::right("details")
                .exact_width(300.0)
                .resizable(false)
                .frame(Frame::none().fill(fill).inner_margin(Margin { left: 0.0, right: 12.0, top: 0.0, bottom: 0.0 }))
                .show_separator_line(false)
                .show(ctx, |ui| {
                    card.inner_margin(Margin::same(20.0)).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        if let Some(a) = self.draw_details(ui, &p, l, ready) {
                            action = Some(a);
                        }
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(fill).inner_margin(Margin::symmetric(12.0, 0.0)))
            .show(ctx, |ui| {
                if let Some(l) = &listing {
                    card.show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        if let Some(a) = self.draw_entries(ui, &p, l, ready) {
                            action = Some(a);
                        }
                    });
                } else if let Some(a) = self.draw_welcome(ui, &p, busy) {
                    action = Some(a);
                }
            });
        self.listing = listing;
        mica::outline(ctx, &p, self.backdrop);
        if let Some(a) = action {
            self.run_action(ctx, a);
        }

        if self.password_prompt.is_some() {
            self.password_dialog(ctx, &p);
        }
        if self.show_create {
            self.create_dialog(ctx, &p, busy);
        }
        if self.show_extract {
            self.extract_dialog(ctx, &p, busy);
        }
        if self.show_settings {
            self.settings_dialog(ctx, &p);
        }
        if self.space_prompt.is_some() {
            self.space_dialog(ctx, &p);
        }
        if self.large_extract_prompt.is_some() {
            self.large_extract_dialog(ctx, &p);
        }
        if self.zip_bomb_prompt.is_some() {
            self.zip_bomb_dialog(ctx, &p);
        }
        if self.overwrite_prompt.is_some() {
            self.overwrite_dialog(ctx, &p);
        }
        self.draw_progress_overlay(ctx, &p);
    }

    /// Clear message with the space an extract needs, shown before it starts.
    fn space_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(sp) = self.space_prompt.clone() else {
            return;
        };
        let lang = self.language;
        let owner = self.backdrop;
        let title = i18n::tr(lang, "Not enough free space");
        let mut done = false;
        let mut go = false;
        let open = mica::dialog(ctx, p, lang, owner, "space_dialog", title, vec2(580.0, 250.0), |ui| {
            let line = i18n::trf(
                lang,
                "This extract needs {} of free space.",
                &[&fmt_bytes(sp.needed)],
            );
            ui.label(RichText::new(line).size(14.0).color(p.text));
            let line = i18n::trf(
                lang,
                "Free space in {}: {}",
                &[&sp.dir.display().to_string(), &fmt_bytes(sp.free)],
            );
            ui.label(RichText::new(line).size(13.0).color(p.sub));
            ui.add_space(6.0);
            ui.label(
                RichText::new(i18n::tr_ui(lang, "Free some space, or choose another folder."))
                    .size(13.0)
                    .color(p.sub),
            );
            mica::dialog_footer(ui, p, |ui| {
                done |= mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 112.0)
                    .clicked();
                go |= mica::button(
                    ui,
                    p,
                    i18n::tr_ui(lang, "Extract anyway"),
                    None,
                    Kind::Primary,
                    true,
                    160.0,
                )
                .clicked();
            });
        });
        if go {
            self.space_prompt = None;
            self.begin_extract_or_ask(sp.archive, sp.target, sp.entries, sp.overwrite);
            return;
        }
        if !open || done {
            self.space_prompt = None;
        }
    }

    /// Confirmation for an extract larger than 10 GB, for safety.
    fn large_extract_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(lp) = self.large_extract_prompt.clone() else {
            return;
        };
        let lang = self.language;
        let owner = self.backdrop;
        let title = i18n::tr(lang, "Large extract");
        let mut done = false;
        let mut go = false;
        let open = mica::dialog(ctx, p, lang, owner, "large_extract_dialog", title, vec2(520.0, 210.0), |ui| {
            let line = i18n::trf(
                lang,
                "This extract is larger than 10 GB ({}).",
                &[&fmt_bytes(lp.needed)],
            );
            ui.label(RichText::new(line).size(14.0).color(p.text));
            ui.add_space(4.0);
            ui.label(
                RichText::new(i18n::tr_ui(lang, "It may take a long time and a lot of disk space. Continue?"))
                    .size(13.0)
                    .color(p.sub),
            );
            mica::dialog_footer(ui, p, |ui| {
                done |= mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 112.0)
                    .clicked();
                go |= mica::button(
                    ui,
                    p,
                    i18n::tr_ui(lang, "Extract anyway"),
                    None,
                    Kind::Primary,
                    true,
                    160.0,
                )
                .clicked();
            });
        });
        if go {
            self.large_extract_prompt = None;
            self.start_extract_inner(lp.archive, lp.target, lp.entries, lp.overwrite, false);
            return;
        }
        if !open || done {
            self.large_extract_prompt = None;
        }
    }

    /// Confirmation when an archive looks like a zip bomb.
    fn zip_bomb_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(zp) = self.zip_bomb_prompt.clone() else {
            return;
        };
        let lang = self.language;
        let owner = self.backdrop;
        let title = i18n::tr(lang, "Possible zip bomb");
        let mut done = false;
        let mut go = false;
        let open = mica::dialog(ctx, p, lang, owner, "zip_bomb_dialog", title, vec2(520.0, 210.0), |ui| {
            let line = i18n::trf(
                lang,
                "This archive has a very high compression ratio ({}:1).",
                &[&zp.ratio.to_string()],
            );
            ui.label(RichText::new(line).size(14.0).color(p.text));
            ui.add_space(4.0);
            ui.label(
                RichText::new(i18n::tr_ui(lang, "It may expand to a huge size and fill the disk. Continue?"))
                    .size(13.0)
                    .color(p.sub),
            );
            mica::dialog_footer(ui, p, |ui| {
                done |= mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 112.0)
                    .clicked();
                go |= mica::button(
                    ui,
                    p,
                    i18n::tr_ui(lang, "Extract anyway"),
                    None,
                    Kind::Primary,
                    true,
                    160.0,
                )
                .clicked();
            });
        });
        if go {
            self.zip_bomb_prompt = None;
            self.start_extract_inner(zp.archive, zp.target, zp.entries, zp.overwrite, false);
            return;
        }
        if !open || done {
            self.zip_bomb_prompt = None;
        }
    }

    /// Asks before existing files at the destination are replaced.
    fn overwrite_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(op) = self.overwrite_prompt.clone() else {
            return;
        };
        let lang = self.language;
        let owner = self.backdrop;
        let title = i18n::tr(lang, "Files already exist");
        let mut done = false;
        let mut replace = false;
        let mut keep = false;
        let open = mica::dialog(
            ctx,
            p,
            lang,
            owner,
            "overwrite_dialog",
            title,
            vec2(560.0, 300.0),
            |ui| {
                let line = i18n::trf(
                    lang,
                    "{} files in the archive already exist in the destination folder.",
                    &[&op.conflicts.to_string()],
                );
                ui.label(RichText::new(line).size(14.0).color(p.text));
                ui.add_space(4.0);
                ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                    for name in &op.sample {
                        ui.label(RichText::new(rtl::display(name).into_owned()).size(12.0).color(p.sub));
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::tr_ui(lang, "Replace them, or keep the existing files?"))
                        .size(13.0)
                        .color(p.sub),
                );
                mica::dialog_footer(ui, p, |ui| {
                    done |= mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 112.0)
                        .clicked();
                    keep |= mica::button(
                        ui,
                        p,
                        i18n::tr_ui(lang, "Keep existing"),
                        None,
                        Kind::Normal,
                        true,
                        132.0,
                    )
                    .clicked();
                    replace |= mica::button(
                        ui,
                        p,
                        i18n::tr_ui(lang, "Replace all"),
                        None,
                        Kind::Primary,
                        true,
                        132.0,
                    )
                    .clicked();
                });
            },
        );
        if replace {
            self.overwrite_prompt = None;
            self.begin_extract(op.archive, op.target, op.entries, true);
            return;
        }
        if keep {
            self.overwrite_prompt = None;
            self.begin_extract(op.archive, op.target, op.entries, false);
            return;
        }
        if !open || done {
            self.overwrite_prompt = None;
        }
    }

    /// A small centered box that shows progress for every long job in the main window.
    fn draw_progress_overlay(&mut self, ctx: &egui::Context, p: &Palette) {
        let (busy, pct, cur, status, archive_name, target_name, files_done, files_total, bytes_done, bytes_total, speed, eta, elapsed) = {
            let s = self.shared.lock().unwrap();
            (
                s.busy,
                s.progress_pct,
                s.current_file.clone(),
                s.status.clone(),
                s.archive_name.clone(),
                s.target_name.clone(),
                s.files_done,
                s.files_total,
                s.bytes_done,
                s.bytes_total,
                s.speed_mb_s,
                s.eta_ms,
                s.elapsed_ms,
            )
        };
        if !busy || self.password_prompt.is_some() {
            return;
        }
        let lang = self.language;
        let paused = self.cancel.is_paused();
        let frac = (pct / 100.0).clamp(0.0, 1.0);
        // WinRAR-style progress window: resizable, with archive/target lines and a stats block.
        let title = i18n::tr_ui(lang, if paused { "Paused" } else { "Working..." }).to_owned();
        egui::Window::new(title.clone())
            .id(Id::new("progress_overlay"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .resizable(true)
            .collapsible(false)
            .title_bar(true)
            .default_width(460.0)
            .min_width(360.0)
            .show(ctx, |ui| {
                ui.add_space(2.0);
                if !archive_name.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(i18n::tr_ui(lang, "Archive:")).size(12.0).color(p.sub));
                        ui.label(RichText::new(rtl::display(&archive_name).into_owned()).size(12.0).color(p.text));
                    });
                }
                if !target_name.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(i18n::tr_ui(lang, "Target:")).size(12.0).color(p.sub));
                        ui.label(RichText::new(rtl::display(&target_name).into_owned()).size(12.0).color(p.text));
                    });
                }
                ui.add_space(6.0);
                let line = if !cur.is_empty() { cur.as_str() } else { status.as_str() };
                ui.label(RichText::new(rtl::display(line).into_owned()).size(12.0).color(p.sub).strong());
                let pct_text = format!("{:.0}%", frac * 100.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&pct_text).size(12.0).color(p.text));
                    progress_bar(ui, p, ui.available_width(), frac, ACCENT);
                });
                ui.add_space(6.0);
                // Stats block.
                let mut stats = Vec::new();
                if files_total > 0 {
                    stats.push(format!("Files: {} / {}", files_done, files_total));
                }
                if bytes_total > 0 {
                    stats.push(format!("Size: {} / {}", fmt_bytes(bytes_done), fmt_bytes(bytes_total)));
                }
                if speed > 0.0 {
                    stats.push(format!("Speed: {:.1} MB/s", speed));
                }
                if let Some(ms) = eta {
                    stats.push(format!("Time left: {}", fmt_clock(ms)));
                }
                if elapsed > 0 {
                    stats.push(format!("Elapsed: {:.1}s", elapsed as f64 / 1000.0));
                }
                for s in &stats {
                    ui.label(RichText::new(s).size(12.0).color(p.sub));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if mica::button(
                        ui,
                        p,
                        i18n::tr_ui(lang, if paused { "Resume" } else { "Pause" }),
                        None,
                        Kind::Normal,
                        true,
                        100.0,
                    )
                    .clicked()
                    {
                        self.cancel.set_paused(!paused);
                    }
                    if mica::button(ui, p, i18n::tr_ui(lang, "Background"), None, Kind::Normal, true, 100.0).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    if mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 100.0).clicked() {
                        self.cancel.cancel();
                    }
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }

    /// Logo, filter box and window buttons.
    fn draw_title_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let lang = self.language;
        let rect = ui.max_rect();
        if mica::CUSTOM_FRAME {
            mica::drag_zone(ui, rect, true);
        }
        if let Some(tex) = &self.logo_tex {
            let logo = Rect::from_center_size(rect.left_center() + vec2(26.0, 0.0), Vec2::splat(20.0));
            egui::Image::new((tex.id(), logo.size())).paint_at(ui, logo);
        }
        let name = Rect::from_min_size(rect.min + vec2(46.0, 0.0), vec2(110.0, rect.height()));
        mica::text_in(ui, name, APP_TITLE, FontId::proportional(13.0), p.text, Align2::LEFT_CENTER);

        let width = (rect.width() - 340.0).clamp(160.0, 400.0);
        let search = Rect::from_center_size(rect.center(), vec2(width, 32.0));
        let filter_id = Id::new(FILTER_ID);
        let focused = ui.memory(|m| m.has_focus(filter_id));
        let border = if focused { ACCENT } else { p.line };
        ui.painter().rect(search, Rounding::same(6.0), p.button, Stroke::new(1.0_f32, border));
        mica::icon(ui.painter(), search.left_center() + vec2(18.0, 0.0), 14.0, Icon::Find, p.sub);
        let inner = Rect::from_min_max(search.min + vec2(34.0, 0.0), search.max - vec2(8.0, 0.0));
        if self.listing.is_some() {
            ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center))).add(
                egui::TextEdit::singleline(&mut self.filter)
                    .id(filter_id)
                    .frame(false)
                    .hint_text(RichText::new(i18n::tr_ui(lang, "Filter entries...")).color(p.sub))
                    .desired_width(inner.width()),
            );
        } else {
            let hint = i18n::tr_ui(lang, "Drop an archive here or click Open...");
            mica::text_in(ui, inner, hint, FontId::proportional(13.0), p.sub, Align2::LEFT_CENTER);
        }
        mica::caption_buttons(ui, p, lang, mica::MAIN_CAPTION);
    }

    fn draw_menu_bar(&mut self, ui: &mut egui::Ui, p: &Palette, busy: bool, wide: bool, has_listing: bool) -> Option<Action> {
        let lang = self.language;
        let ready = has_listing && !busy;
        let mut action = None;
        #[cfg(windows)]
        let settings = if self.update_available_dot { "Settings*" } else { "Settings" };
        #[cfg(not(windows))]
        let settings = "Settings";
        let mut open_fav: Option<PathBuf> = None;
        egui::menu::bar(ui, |ui| {
            ui.menu_button(i18n::tr_ui(lang, "File"), |ui| {
                if ui.button(i18n::tr_ui(lang, "Open...")).clicked() { action = Some(Action::Open); ui.close_menu(); }
                if ui.button(i18n::tr_ui(lang, "Add to Archive...")).clicked() { action = Some(Action::Add); ui.close_menu(); }
                ui.separator();
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Extract To..."))).clicked() {
                    action = Some(Action::ExtractTo); ui.close_menu();
                }
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Test Archive"))).clicked() {
                    action = Some(Action::Test); ui.close_menu();
                }
                ui.separator();
                if ui.button(i18n::tr_ui(lang, "Exit")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    ui.close_menu();
                }
            });
            ui.menu_button(i18n::tr_ui(lang, "Commands"), |ui| {
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Extract Here"))).clicked() {
                    action = Some(Action::ExtractHere); ui.close_menu();
                }
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Extract to Folder"))).clicked() {
                    action = Some(Action::ExtractFolder); ui.close_menu();
                }
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Smart Extract"))).clicked() {
                    action = Some(Action::Smart); ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Clear Current View"))).clicked() {
                    action = Some(Action::ClearView); ui.close_menu();
                }
            });
            ui.menu_button(i18n::tr_ui(lang, "Tools"), |ui| {
                if ui.add_enabled(has_listing, egui::Button::new(i18n::tr_ui(lang, "Find"))).clicked() {
                    action = Some(Action::Find); ui.close_menu();
                }
                if ui.add_enabled(has_listing, egui::Button::new(i18n::tr_ui(lang, "Info"))).clicked() {
                    action = Some(Action::Info); ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(ready, egui::Button::new(i18n::tr_ui(lang, "Save UTF-8 Copy"))).clicked() {
                    action = Some(Action::SaveUtf8Copy); ui.close_menu();
                }
            });
            ui.menu_button(i18n::tr_ui(lang, "Favourites"), |ui| {
                if self.favourites.is_empty() {
                    ui.add_enabled(false, egui::Button::new(i18n::tr_ui(lang, "No favourites")));
                }
                for fav in &self.favourites {
                    let name = fav.file_name().unwrap_or(fav.as_os_str()).to_string_lossy();
                    let label = RichText::new(rtl::display(&name).into_owned()).size(13.0);
                    let resp = ui.add(egui::Button::new(label));
                    let resp = resp.on_hover_text(rtl::display(&fav.display().to_string()).into_owned());
                    if resp.clicked() {
                        open_fav = Some(fav.clone());
                        ui.close_menu();
                    }
                }
                if let Some(current) = self.listing.as_ref().map(|l| l.archive_path.clone()) {
                    ui.separator();
                    let exists = self.favourites.iter().any(|f| f == &current);
                    if ui
                        .add_enabled(!exists, egui::Button::new(i18n::tr_ui(lang, "Add Current Archive")))
                        .clicked()
                    {
                        self.favourites.push(current);
                        Self::save_favourites(&self.favourites);
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button(i18n::tr_ui(lang, "Options"), |ui| {
                ui.menu_button(i18n::tr_ui(lang, "Theme"), |ui| {
                    for (theme, label) in ThemeMode::ALL {
                        if ui.selectable_label(self.theme == theme, i18n::tr_ui(lang, label)).clicked() {
                            self.set_theme(theme);
                            ui.close_menu();
                        }
                    }
                });
                ui.separator();
                if ui.button(i18n::tr_ui(lang, settings)).clicked() {
                    action = Some(Action::Settings); ui.close_menu();
                }
                ui.separator();
                if ui.button(i18n::tr_ui(lang, "GitHub Repository")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(GITHUB_URL));
                    ui.close_menu();
                }
            });
            ui.menu_button(i18n::tr_ui(lang, "Help"), |ui| {
                let about = i18n::trf(lang, "RustyRAR v{} by Sujalx7", &[APP_VERSION]);
                ui.label(RichText::new(about).small().color(p.sub));
            });
        });
        if let Some(path) = open_fav {
            self.open_archive(path);
        }
        let _ = (busy, wide);
        action
    }

    fn draw_toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, busy: bool, wide: bool) -> Option<Action> {
        let lang = self.language;
        let has_listing = self.listing.is_some();
        let ready = has_listing && !busy;
        #[cfg(windows)]
        let settings = if self.update_available_dot { "Settings*" } else { "Settings" };
        #[cfg(not(windows))]
        let settings = "Settings";
        // WinRAR toolbar order for the commands the app has: Add, Extract To,
        // Test, Find, Info. Open lives in the File menu. Smart and Settings stay
        // as extra buttons, and Settings keeps the update mark.
        let groups: [&[(&str, Icon, Action, bool)]; 4] = [
            &[("Add", Icon::Add, Action::Add, !busy)],
            &[
                ("Extract To", Icon::ExtractTo, Action::ExtractTo, ready),
                ("Smart", Icon::Smart, Action::Smart, ready),
                ("Test", Icon::Check, Action::Test, ready),
            ],
            &[
                ("Find", Icon::Find, Action::Find, has_listing),
                ("Info", Icon::Info, Action::Info, has_listing && wide),
            ],
            &[(settings, Icon::Settings, Action::Settings, true)],
        ];
        // Some languages need more room than others: without it, only the icons are shown.
        const GAP: f32 = 2.0;
        const DIVIDER: f32 = 13.0;
        const MORE: f32 = 38.0;
        let full: f32 = groups
            .iter()
            .flat_map(|g| g.iter())
            .map(|(label, ..)| {
                let text = i18n::tr_ui(lang, label).to_owned();
                let galley = ui.painter().layout_no_wrap(text, FontId::proportional(14.0), p.text);
                galley.size().x + 24.0 + mica::SUBTLE_PAD * 2.0 + GAP
            })
            .sum();
        let labels = full + (groups.len() as f32 - 1.0) * (DIVIDER + GAP) + MORE <= ui.available_width();

        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (i, group) in groups.iter().enumerate() {
                if i > 0 {
                    let (r, _) = ui.allocate_exact_size(vec2(DIVIDER, 34.0), Sense::hover());
                    ui.painter().vline(r.center().x, r.shrink(8.0).y_range(), Stroke::new(1.0_f32, p.line));
                }
                for (label, icon, act, enabled) in *group {
                    let name = i18n::tr_ui(lang, label);
                    let text = if labels { name.as_str() } else { "" };
                    let mut b = mica::named_button(ui, p, text, Some(*icon), Kind::Subtle, *enabled, 0.0, name.as_str());
                    if *label == "Smart" {
                        b = b.on_hover_text(i18n::tr_ui(lang, "Smart Extract (BandiZip-style)"));
                    } else if !labels {
                        b = b.on_hover_text(name);
                    }
                    if b.clicked() {
                        action = Some(*act);
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let options = i18n::tr_ui(lang, "Options");
                let more = mica::named_button(ui, p, "", Some(Icon::More), Kind::Subtle, true, MORE, options);
                let id = Id::new("more_options");
                if more.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(id));
                }
                egui::popup::popup_below_widget(
                    ui,
                    id,
                    &more,
                    egui::popup::PopupCloseBehavior::CloseOnClick,
                    |ui| {
                        ui.set_min_width(230.0);
                        for (label, act) in [
                            ("Extract Here", Action::ExtractHere),
                            ("Extract to Folder", Action::ExtractFolder),
                            ("Clear Current View", Action::ClearView),
                        ] {
                            let item = egui::SelectableLabel::new(false, i18n::tr_ui(lang, label));
                            if ui.add_enabled(ready, item).clicked() {
                                action = Some(act);
                            }
                        }
                        ui.separator();
                        for (theme, label) in ThemeMode::ALL {
                            if ui.selectable_label(self.theme == theme, i18n::tr_ui(lang, label)).clicked() {
                                self.set_theme(theme);
                            }
                        }
                        ui.separator();
                        if ui.selectable_label(false, i18n::tr_ui(lang, "GitHub Repository")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(GITHUB_URL));
                        }
                        if ui.selectable_label(false, i18n::tr_ui(lang, "Exit")).clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let about = i18n::trf(lang, "RustyRAR v{} by Sujalx7", &[APP_VERSION]);
                        ui.label(RichText::new(about).small().color(p.sub));
                    },
                );
            });
        });
        action
    }

    /// Progress, errors, messages and totals.
    fn draw_status_bar(&mut self, ui: &mut egui::Ui, p: &Palette, busy: bool) {
        let lang = self.language;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(i18n::tr_ui(lang, "Made by Sujal🌸")).small().color(p.sub));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if busy {
                    let (pct, cur_file) = {
                        let s = self.shared.lock().unwrap();
                        (s.progress_pct, s.current_file.clone())
                    };
                    let frac = (pct / 100.0).clamp(0.0, 1.0);
                    progress_bar(ui, p, 220.0, frac, ACCENT);
                    ui.label(RichText::new(format!("{:.0}%", frac * 100.0)).size(13.0));
                    if ui.small_button(i18n::tr_ui(lang, "Cancel")).clicked() {
                        self.cancel.cancel();
                    }
                    ui.add(egui::Label::new(RichText::new(cur_file).size(13.0).color(p.sub)).truncate());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
                    return;
                }
                let (text, color) = if let Some(err) = &self.last_error {
                    (err.clone(), p.error)
                } else if let Some(msg) = &self.toast {
                    (msg.clone(), p.ok)
                } else if let Some(l) = &self.listing {
                    let mut totals = i18n::trf(
                        lang,
                        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
                        &[
                            &l.folder_count.to_string(),
                            &l.entry_count.to_string(),
                            &fmt_bytes(l.total_uncompressed),
                            &fmt_bytes(l.total_compressed),
                            l.format_label.as_str(),
                        ],
                    );
                    // WinRAR-style selection segment.
                    if !self.selected.is_empty() {
                        let (mut sel_count, mut sel_unpacked, mut sel_packed) = (0usize, 0u64, 0u64);
                        for e in &l.entries {
                            let norm = normalize_archive_path(&e.path);
                            if self.selected.contains(&norm) {
                                sel_count += 1;
                                if !e.is_dir {
                                    sel_unpacked += e.size;
                                    sel_packed += e.compressed_size.unwrap_or(e.size);
                                }
                            }
                        }
                        // Folders are shown as rows but are not single archive entries;
                        // count them too so the segment is not misleading.
                        let folder_selected = self.selected.len().saturating_sub(sel_count);
                        sel_count = self.selected.len();
                        let seg = i18n::trf(
                            lang,
                            "  •  {} selected ({} / {})",
                            &[
                                &sel_count.to_string(),
                                &fmt_bytes(sel_unpacked),
                                &fmt_bytes(sel_packed),
                            ],
                        );
                        let _ = folder_selected;
                        totals.push_str(&seg);
                    }
                    (totals, p.sub)
                } else {
                    let key = "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2";
                    (i18n::trf(lang, key, &[APP_VERSION]), p.sub)
                };
                ui.add(egui::Label::new(RichText::new(text).size(13.0).color(color)).truncate());
            });
        });
    }

    /// Main area while no archive is open.
    fn draw_welcome(&self, ui: &mut egui::Ui, p: &Palette, busy: bool) -> Option<Action> {
        const BUTTON: f32 = 190.0;
        let lang = self.language;
        let mut action = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() - 270.0).max(0.0) / 2.0);
            if let Some(tex) = &self.logo_tex {
                ui.image((tex.id(), Vec2::splat(96.0)));
            }
            ui.add_space(12.0);
            let title = i18n::tr_ui(lang, "Drop an archive here to open");
            ui.label(RichText::new(title).font(mica::semibold(22.0)).color(p.text));
            let formats = "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST";
            ui.label(RichText::new(i18n::tr_ui(lang, formats)).color(p.sub));
            ui.add_space(16.0);
            let (row, _) = ui.allocate_exact_size(vec2(BUTTON * 2.0 + 8.0, 38.0), Sense::hover());
            let mut ui = ui.new_child(
                UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)),
            );
            for (label, icon, kind, act) in [
                ("Open Archive", Icon::Open, Kind::Primary, Action::Open),
                ("Create Archive", Icon::Add, Kind::Normal, Action::Add),
            ] {
                if mica::button(&mut ui, p, i18n::tr_ui(lang, label), Some(icon), kind, !busy, BUTTON).clicked() {
                    action = Some(act);
                }
            }
        });
        action
    }

    fn password_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let lang = self.language;
        let Some(prompt) = &mut self.password_prompt else {
            return;
        };
        let (mut submit, mut cancel) = (false, false);
        let title = i18n::tr(lang, "Password required");
        let size = vec2(440.0, 200.0);
        let open = mica::dialog(ctx, p, lang, self.backdrop, "password_dialog", title, size, |ui| {
            submit |= Self::password_fields(ui, p, lang, prompt);
            mica::dialog_footer(ui, p, |ui| {
                let no = i18n::tr_ui(lang, "Cancel");
                cancel |= mica::button(ui, p, no, None, Kind::Normal, true, 112.0).clicked();
                let yes = i18n::tr_ui(lang, "OK");
                submit |= mica::button(ui, p, yes, None, Kind::Primary, true, 112.0).clicked();
            });
        });
        if cancel || !open {
            self.password_prompt = None;
        } else if submit {
            self.accept_password();
            ctx.request_repaint();
        }
    }

    fn rar_ready(&self) -> bool {
        let path = self.rar_exe_path.trim();
        !path.is_empty() && std::path::Path::new(path).is_file()
    }

    fn add_inputs(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if !self.create_inputs.contains(&path) {
                self.create_inputs.push(path);
            }
        }
    }

    fn create_dialog(&mut self, ctx: &egui::Context, p: &Palette, busy: bool) {
        if self.create_output.trim().is_empty() && !self.create_inputs.is_empty() {
            let ext = self.create_format.extension();
            let stem = self.create_inputs.first().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into());
            self.create_output = format!("{stem}.{ext}");
        }
        let lang = self.language;
        let owner = self.backdrop;
        let (mut create, mut cancel) = (false, false);
        let title = i18n::tr(lang, "Create Archive");
        let size = vec2(580.0, 515.0);
        let open = mica::dialog(ctx, p, lang, owner, "create_dialog", title, size, |ui| {
            let dropped: Vec<PathBuf> =
                ui.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
            self.add_inputs(dropped);

            ui.horizontal(|ui| {
                let files = i18n::tr_ui(lang, "Add Files");
                if mica::button(ui, p, files, Some(Icon::File), Kind::Normal, true, 0.0).clicked() {
                    self.add_inputs(dialogs::pick_files_dialog(lang));
                }
                let folder = i18n::tr_ui(lang, "Add Folder");
                if mica::button(ui, p, folder, Some(Icon::Folder), Kind::Normal, true, 0.0).clicked() {
                    self.add_inputs(dialogs::pick_folder_dialog(lang, "Select Folder to Compress"));
                }
                let any = !self.create_inputs.is_empty();
                if mica::button(ui, p, i18n::tr_ui(lang, "Clear"), None, Kind::Subtle, any, 0.0).clicked() {
                    self.create_inputs.clear();
                }
            });
            ui.add_space(4.0);
            self.draw_inputs(ui, p);

            // Inline archive path field with Browse (WinRAR-style).
            section(ui, i18n::tr_ui(lang, "Archive name:"));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 90.0).max(120.0);
                mica::text_field(ui, p, &mut self.create_output, "archive.zip", width, None);
                if mica::button(ui, p, i18n::tr_ui(lang, "Browse..."), None, Kind::Normal, true, 0.0).clicked() {
                    // Use save dialog to pick output path, then put into field.
                    let ext = self.create_format.extension();
                    let stem = self.create_inputs.first().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into());
                    let default_name = format!("{stem}.{ext}");
                    if let Some(out) = dialogs::save_archive_dialog(lang, None, &default_name, ext) {
                        self.create_output = out.display().to_string();
                    }
                }
            });

            let formats = [
                ArchiveFormat::Zip,
                ArchiveFormat::SevenZ,
                ArchiveFormat::Rar,
                ArchiveFormat::TarGz,
                ArchiveFormat::Tar,
                ArchiveFormat::Zst,
            ]
            .map(|f| (f, f.label()));
            section(ui, i18n::tr_ui(lang, "Format:"));
            mica::segmented(ui, p, &mut self.create_format, &formats);
            let is_rar = self.create_format == ArchiveFormat::Rar;
            let rar_ready = is_rar && self.rar_ready();
            if rar_ready {
                let used = i18n::trf(lang, "Using external Rar.exe: {}", &[self.rar_exe_path.trim()]);
                ui.add(egui::Label::new(RichText::new(used).size(13.0).color(p.ok)).truncate());
            } else if is_rar {
                let missing = i18n::tr_ui(lang, "Creating .rar requires WinRAR's external Rar.exe.");
                ui.add(egui::Label::new(RichText::new(missing).size(13.0).color(p.icon)).wrap());
                if ui.link(i18n::tr_ui(lang, "Configure in Settings")).clicked() {
                    self.show_settings = true;
                }
            }

            section(ui, i18n::tr_ui(lang, "Compression:"));
            let levels = [
                (CompressionLevel::Store, "Store"),
                (CompressionLevel::Fast, "Fast"),
                (CompressionLevel::Normal, "Normal"),
                (CompressionLevel::Maximum, "Max"),
            ]
            .map(|(level, key)| (level, i18n::tr(lang, key)));
            mica::segmented(ui, p, &mut self.create_level, &levels);

            section(ui, i18n::tr_ui(lang, "Split to volumes:"));
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("create_split_preset")
                    .selected_text(self.create_split_preset.label(lang))
                    .show_ui(ui, |ui| {
                        for preset in [
                            SplitPreset::None,
                            SplitPreset::Mb10,
                            SplitPreset::Mb100,
                            SplitPreset::Mb700,
                            SplitPreset::Gb2,
                            SplitPreset::Gb4,
                            SplitPreset::Custom,
                        ] {
                            ui.selectable_value(
                                &mut self.create_split_preset,
                                preset,
                                preset.label(lang),
                            );
                        }
                    });
                if self.create_split_preset == SplitPreset::Custom {
                    let width = (ui.available_width() - 80.0).max(80.0);
                    mica::text_field(ui, p, &mut self.create_split_custom, "100", width, None);
                    egui::ComboBox::from_id_salt("create_split_unit")
                        .width(70.0)
                        .selected_text(self.create_split_unit.label())
                        .show_ui(ui, |ui| {
                            for unit in SplitUnit::ALL {
                                ui.selectable_value(&mut self.create_split_unit, unit, unit.label());
                            }
                        });
                }
            });
            let split_res = self.resolved_create_volume_size();
            if let Err(err) = &split_res {
                ui.label(egui::RichText::new(err).size(12.0).color(p.icon));
            }

            if self.create_format.supports_encryption() || is_rar {
                section(ui, i18n::tr_ui(lang, "Password (optional):"));
                let width = ui.available_width();
                let show_password = i18n::tr_ui(lang, "Show password");
                let secret = Some((&mut self.create_show_password, show_password.as_str()));
                mica::text_field(ui, p, &mut self.create_password, "", width, secret);
            }

            // WinRAR-style options.
            section(ui, i18n::tr_ui(lang, "Options:"));
            ui.checkbox(&mut self.create_delete_source, i18n::tr_ui(lang, "Delete source files after archiving"));
            ui.checkbox(&mut self.create_overwrite, i18n::tr_ui(lang, "Overwrite existing archive"));
            ui.checkbox(&mut self.create_test_after, i18n::tr_ui(lang, "Test archive after creating"));

            let ready = !self.create_inputs.is_empty() && !busy && split_res.is_ok() && (!is_rar || rar_ready) && !self.create_output.trim().is_empty();
            mica::dialog_footer(ui, p, |ui| {
                let no = i18n::tr_ui(lang, "Cancel");
                cancel |= mica::button(ui, p, no, None, Kind::Normal, true, 112.0).clicked();
                create |= mica::button(ui, p, i18n::tr_ui(lang, "OK"), None, Kind::Primary, ready, 140.0).clicked();
            });
        });
        if !open || cancel {
            self.close_create();
        }
        if create {
            self.create_from_dialog();
        }
    }

    /// Files and folders to compress, each one with a button to remove it.
    fn draw_inputs(&mut self, ui: &mut egui::Ui, p: &Palette) {
        const ROW: f32 = 32.0;
        let lang = self.language;
        let (card, _) = ui.allocate_exact_size(vec2(ui.available_width(), 140.0), Sense::hover());
        ui.painter().rect(card, Rounding::same(8.0), p.card, Stroke::new(1.0_f32, p.line));
        if self.create_inputs.is_empty() {
            let title = Rect::from_center_size(card.center() - vec2(0.0, 11.0), vec2(card.width() - 24.0, 22.0));
            let text = i18n::tr_ui(lang, "Drop files or folders here");
            mica::text_in(ui, title, text, mica::semibold(15.0), p.text, Align2::CENTER_CENTER);
            let sub = title.translate(vec2(0.0, 23.0));
            let text = i18n::tr_ui(lang, "No files or folders selected.");
            mica::text_in(ui, sub, text, FontId::proportional(13.0), p.sub, Align2::CENTER_CENTER);
            return;
        }
        let mut remove = None;
        let mut list = ui.new_child(UiBuilder::new().max_rect(card.shrink(4.0)));
        list.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().auto_shrink([false; 2]).show_rows(
            &mut list,
            ROW,
            self.create_inputs.len(),
            |ui, range| {
                for i in range {
                    let path = &self.create_inputs[i];
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    let glyph = if path.is_dir() { Icon::Folder } else { Icon::File };
                    mica::icon(ui.painter(), row.left_center() + vec2(18.0, 0.0), 16.0, glyph, p.icon);
                    let close = Rect::from_center_size(row.right_center() - vec2(24.0, 0.0), Vec2::splat(26.0));
                    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                    let mut text =
                        Rect::from_min_max(row.min + vec2(36.0, 0.0), pos2(close.left() - 8.0, row.bottom()));
                    let used =
                        mica::text_in(ui, text, &name, FontId::proportional(13.0), p.text, Align2::LEFT_CENTER);
                    text.min.x += used + 12.0;
                    if let Some(folder) = path.parent().filter(|_| text.width() > 40.0) {
                        let folder = folder.to_string_lossy();
                        mica::text_in(ui, text, &folder, FontId::proportional(12.0), p.sub, Align2::LEFT_CENTER);
                    }
                    let label = i18n::tr_ui(lang, "Remove");
                    let resp = ui.interact(close, ui.id().with(("remove", i)), Sense::click());
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label}: {name}"))
                    });
                    if resp.hovered() || resp.has_focus() {
                        ui.painter().rect_filled(close, Rounding::same(4.0), p.hover);
                    }
                    mica::icon(ui.painter(), close.center(), 13.0, Icon::Remove, p.sub);
                    if resp.on_hover_text(label).clicked() {
                        remove = Some(i);
                    }
                }
            },
        );
        if let Some(i) = remove {
            self.create_inputs.remove(i);
        }
    }

    /// The dialog keeps the password, so it must open hidden the next time.
    fn close_create(&mut self) {
        self.show_create = false;
        self.create_show_password = false;
        self.create_output.clear();
    }

    fn create_from_dialog(&mut self) {
        let out = std::path::PathBuf::from(self.create_output.trim());
        if out.as_os_str().is_empty() {
            return;
        }
        let ext = self.create_format.extension();
        // Ensure extension matches format if missing.
        let out = if out.extension().is_none() {
            out.with_extension(ext.trim_start_matches('.'))
        } else {
            out
        };
        let volume_size = match self.resolved_create_volume_size() {
            Ok(v) => v,
            Err(_) => return,
        };
        let pw = (!self.create_password.is_empty()).then(|| self.create_password.clone());
        let inputs = self.create_inputs.clone();
        let delete_source = self.create_delete_source;
        let test_after = self.create_test_after;
        self.close_create();
        self.start_create_direct(inputs, out, self.create_format, self.create_level, pw, volume_size, delete_source, test_after);
    }

    fn resolved_create_volume_size(&self) -> Result<Option<u64>, String> {
        match self.create_split_preset {
            SplitPreset::None => Ok(None),
            SplitPreset::Mb10 => Ok(Some(10 * 1024 * 1024)),
            SplitPreset::Mb100 => Ok(Some(100 * 1024 * 1024)),
            SplitPreset::Mb700 => Ok(Some(700 * 1024 * 1024)),
            SplitPreset::Gb2 => Ok(Some(2 * 1024 * 1024 * 1024)),
            SplitPreset::Gb4 => Ok(Some(4 * 1024 * 1024 * 1024)),
            SplitPreset::Custom => split_size_bytes(&self.create_split_custom, self.create_split_unit)
                .map(Some)
                .map_err(|_| {
                    i18n::tr(
                        self.language,
                        "Invalid volume size. Enter a size of at least 4 KB, such as 100M or 1.5G.",
                    )
                    .to_owned()
                }),
        }
    }


    fn extract_dialog(&mut self, ctx: &egui::Context, p: &Palette, busy: bool) {
        let lang = self.language;
        let owner = self.backdrop;
        let archive = self.extract_archive.clone();
        let Some(archive) = archive else {
            self.show_extract = false;
            return;
        };
        let (mut ok, mut cancel) = (false, false);
        let title = i18n::tr(lang, "Extract Files");
        let size = vec2(560.0, 320.0);
        let open = mica::dialog(ctx, p, lang, owner, "extract_dialog", title, size, |ui| {
            let name = archive.file_name().unwrap_or_default().to_string_lossy();
            ui.label(RichText::new(i18n::trf(lang, "Extract from: {}", &[&name])).size(13.0).color(p.sub));
            ui.add_space(6.0);
            section(ui, i18n::tr_ui(lang, "Extract to:"));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 90.0).max(120.0);
                mica::text_field(ui, p, &mut self.extract_dest, "", width, None);
                if mica::button(ui, p, i18n::tr_ui(lang, "Browse..."), None, Kind::Normal, true, 0.0).clicked() {
                    if let Some(dir) = dialogs::pick_folder_dialog(lang, "Select Extract Folder") {
                        self.extract_dest = dir.display().to_string();
                    }
                }
            });
            ui.add_space(6.0);
            section(ui, i18n::tr_ui(lang, "Options:"));
            ui.checkbox(&mut self.extract_overwrite, i18n::tr_ui(lang, "Overwrite existing files"));
            ui.checkbox(&mut self.extract_new_folder, i18n::tr_ui(lang, "Extract to new folder"));
            let ready = !busy && !self.extract_dest.trim().is_empty();
            mica::dialog_footer(ui, p, |ui| {
                cancel |= mica::button(ui, p, i18n::tr_ui(lang, "Cancel"), None, Kind::Normal, true, 112.0).clicked();
                ok |= mica::button(ui, p, i18n::tr_ui(lang, "OK"), None, Kind::Primary, ready, 140.0).clicked();
            });
        });
        if !open || cancel {
            self.show_extract = false;
            self.extract_archive = None;
        }
        if ok {
            let dest = std::path::PathBuf::from(self.extract_dest.trim());
            let target = if self.extract_new_folder {
                ExtractTarget::ToFolder
            } else {
                ExtractTarget::Custom(dest)
            };
            let archive = self.extract_archive.clone().unwrap();
            let overwrite = self.extract_overwrite;
            let entries = self.selection_for_extract();
            self.show_extract = false;
            self.extract_archive = None;
            self.start_extract(archive, target, entries, overwrite);
        }
    }

    fn settings_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let lang = self.language;
        let owner = self.backdrop;
        let mut done = false;
        let title = i18n::tr(lang, "Settings");
        let size = vec2(600.0, 480.0);
        let open = mica::dialog(ctx, p, lang, owner, "settings_dialog", title, size, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            settings_card(ui, p, |ui| {
                settings_row(ui, p, i18n::tr_ui(lang, "Color theme:"), 300.0, |ui| {
                    let mut theme = self.theme;
                    let options = [
                        (ThemeMode::System, i18n::tr(lang, "System")),
                        (ThemeMode::Light, i18n::tr(lang, "Light")),
                        (ThemeMode::Dark, i18n::tr(lang, "Dark")),
                    ];
                    mica::segmented(ui, p, &mut theme, &options);
                    if theme != self.theme {
                        self.set_theme(theme);
                    }
                });
                settings_row(ui, p, i18n::tr_ui(lang, "Language:"), 300.0, |ui| {
                    let mut chosen = lang;
                    egui::ComboBox::from_id_salt("language_select")
                        .width(180.0)
                        .selected_text(chosen.label())
                        .show_ui(ui, |ui| {
                            for lang in Language::ALL {
                                ui.selectable_value(&mut chosen, lang, lang.label());
                            }
                        });
                    if chosen != lang {
                        self.language = chosen;
                        Self::save_language(chosen);
                        Self::relabel_context_menu(self);
                    }
                });
            });
            settings_card(ui, p, |ui| {
                let lang = self.language;
                settings_row(ui, p, i18n::tr_ui(lang, "Close when done:"), 300.0, |ui| {
                    let mut enabled = self.quick_close_delay_secs > 0;
                    if ui.checkbox(&mut enabled, "").changed() {
                        if enabled {
                            if self.quick_close_delay_secs == 0 {
                                self.quick_close_delay_secs = 3;
                            }
                        } else {
                            self.quick_close_delay_secs = 0;
                        }
                        Self::save_quick_close_delay(self.quick_close_delay_secs);
                    }
                    let mut delay = self.quick_close_delay_secs;
                    if enabled {
                        egui::ComboBox::from_id_salt("quick_close_delay")
                            .width(120.0)
                            .selected_text(if delay == 0 { "Off".to_string() } else { format!("{} s", delay) })
                            .show_ui(ui, |ui| {
                                for &d in &[1u64, 3, 5] {
                                    ui.selectable_value(&mut delay, d, format!("{} s", d));
                                }
                            });
                        if delay != self.quick_close_delay_secs {
                            self.quick_close_delay_secs = delay;
                            Self::save_quick_close_delay(delay);
                        }
                    }
                });
            });
            settings_card(ui, p, |ui| self.draw_rar_settings(ui, p));
            #[cfg(windows)]
            {
                settings_card(ui, p, |ui| {
                    let label = i18n::tr_ui(lang, "Windows Explorer right-click menu (HKCU, no admin)");
                    settings_row(ui, p, label.as_str(), 60.0, |ui| {
                        let mut enabled = self.ctx_menu_enabled;
                        if mica::toggle(ui, p, &mut enabled, label.as_str()) {
                            let rar = self.rar_exe_path.trim();
                            let rar = (!rar.is_empty()).then_some(rar);
                            match context_menu::set_enabled(enabled, lang, rar) {
                                Ok(st) => {
                                    self.ctx_menu_enabled = st.enabled;
                                    self.settings_error = None;
                                }
                                Err(e) => self.settings_error = Some(e),
                            }
                        }
                    });
                });
                settings_card(ui, p, |ui| self.draw_updates(ui, p));
            }
            if let Some(err) = &self.settings_error {
                ui.label(RichText::new(err).size(13.0).color(p.error));
            }
            mica::dialog_footer(ui, p, |ui| {
                done |= mica::button(ui, p, i18n::tr_ui(lang, "OK"), None, Kind::Primary, true, 112.0).clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let about = i18n::tr_ui(lang, "About RustyRAR by Sujalx7 —");
                    ui.label(RichText::new(about).size(13.0).color(p.sub));
                    ui.hyperlink_to(RichText::new("github.com/Sujalx77/Rustyrar").size(13.0), GITHUB_URL);
                });
            });
        });
        self.show_settings = open && !done;
        if !self.show_settings {
            self.settings_error = None;
        }
    }

    /// Path of the external Rar.exe that creates .rar archives.
    fn draw_rar_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let lang = self.language;
        let title = i18n::tr_ui(lang, "External RAR Encoder (optional, Total Commander style)");
        ui.label(RichText::new(title).size(14.0));
        let about = "Point to WinRAR's Rar.exe to enable creating .rar archives without bundling proprietary code.";
        ui.label(RichText::new(i18n::tr_ui(lang, about)).size(12.5).color(p.sub));
        ui.horizontal(|ui| {
            // The buttons go first, from the right, and the field takes what is left.
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 34.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let mut found = None;
                    if mica::button(ui, p, i18n::tr_ui(lang, "Auto-detect"), None, Kind::Normal, true, 0.0).clicked() {
                        found = Self::detect_rar_exe();
                        self.settings_error = found.is_none().then(|| {
                            i18n::tr_ui(lang, "Rar.exe not found in default WinRAR paths or PATH.").to_owned()
                        });
                    }
                    if mica::button(ui, p, i18n::tr_ui(lang, "Browse..."), None, Kind::Normal, true, 0.0).clicked() {
                        found = dialogs::pick_rar_exe_dialog(lang);
                    }
                    if let Some(path) = found {
                        self.rar_exe_path = path.to_string_lossy().into_owned();
                        Self::save_rar_exe_path(&self.rar_exe_path);
                        self.settings_error = None;
                    }
                    let width = ui.available_width();
                    let hint = r"C:\Program Files\WinRAR\Rar.exe";
                    if mica::text_field(ui, p, &mut self.rar_exe_path, hint, width, None).changed() {
                        Self::save_rar_exe_path(&self.rar_exe_path);
                    }
                },
            );
        });
        let (state, color) = if self.rar_ready() {
            ("Status: Rar.exe found — creating .rar archives is enabled.", p.ok)
        } else {
            ("Status: Not configured (extracting .rar still works built-in).", p.sub)
        };
        ui.label(RichText::new(i18n::tr_ui(lang, state)).size(12.5).color(color));
    }

    #[cfg(windows)]
    fn draw_updates(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let lang = self.language;
        let title = format!(
            "{}  •  {}",
            i18n::tr_ui(lang, "Updates"),
            i18n::trf(lang, "Current: v{}", &[APP_VERSION])
        );
        settings_row(ui, p, &title, 180.0, |ui| {
            let ready = !self.update_checking;
            if mica::button(ui, p, i18n::tr_ui(lang, "Check now"), None, Kind::Normal, ready, 0.0).clicked() {
                self.trigger_update_check(ui.ctx().clone());
            }
        });
        let (text, color) = if self.update_checking {
            (i18n::tr_ui(lang, "Checking GitHub Releases...").to_owned(), p.sub)
        } else if let Some(err) = &self.update_error {
            (err.clone(), p.error)
        } else if let Some(info) = &self.update_info {
            if info.update_available {
                (i18n::trf(lang, "New version v{} available!", &[&info.latest_version]), p.icon)
            } else {
                (i18n::tr_ui(lang, "You are on the latest version.").to_owned(), p.ok)
            }
        } else {
            return;
        };
        ui.label(RichText::new(text).size(13.0).color(color));
        if self.update_error.is_some() {
            let url = self
                .update_info
                .as_ref()
                .map(|i| i.release_url.clone())
                .unwrap_or_else(|| "https://github.com/Sujalx77/Rustyrar/releases".to_owned());
            let open = i18n::tr_ui(lang, "Open release page");
            if mica::button(ui, p, open, None, Kind::Normal, true, 0.0).clicked() {
                updater::open_url(&url);
            }
            return;
        }
        let Some(info) = self.update_info.clone().filter(|i| i.update_available && !self.update_checking) else {
            return;
        };
        if let (Some(url), Some(name)) = (info.installer_url, info.installer_name) {
            let install = i18n::tr_ui(lang, "Download & Install Update");
            if mica::button(ui, p, install, None, Kind::Primary, true, 0.0).clicked() {
                match updater::download_and_launch_installer(&url, &name, info.checksums_url.as_deref()) {
                    Ok(_) => ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close),
                    Err(e) => self.update_error = Some(e),
                }
            }
        }
        // Manual download that does not use the in-app downloader.
        let release_url = info.release_url.clone();
        let manual = i18n::tr_ui(lang, "Download from GitHub");
        if mica::button(ui, p, manual, None, Kind::Normal, true, 0.0).clicked() {
            updater::open_url(&release_url);
        }
    }
}

/// Numbers under the progress bar of a quick window.
struct QuickStats {
    elapsed_ms: u64,
    eta_ms: Option<u64>,
    speed_mb_s: f64,
    files: (u64, u64),
    bytes: (u64, u64),
}

impl QuickStats {
    fn draw(&self, ui: &mut egui::Ui, p: &Palette, lang: Language, paused: bool) {
        let known = |ok: bool, text: String| if ok { text } else { "—".to_owned() };
        let elapsed = fmt_clock(self.elapsed_ms);
        let left = self.eta_ms.filter(|_| !paused).map_or_else(|| "—".to_owned(), fmt_clock);
        let speed = known(!paused && self.speed_mb_s > 0.0, format!("{:.1} MB/s", self.speed_mb_s));
        let files = known(self.files.1 > 0, format!("{} / {}", self.files.0, self.files.1));
        let bytes = known(
            self.bytes.1 > 0,
            format!("{} / {}", fmt_bytes(self.bytes.0), fmt_bytes(self.bytes.1)),
        );
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        // A narrow window uses a smaller value font and gives the processed size more room,
        // so none of the values is cut off.
        let narrow = row.width() < 460.0;
        let value_size = if narrow { 13.0 } else { 14.0 };
        // The processed size is the longest value, so it gets the widest column.
        let shares = if narrow {
            [0.17, 0.17, 0.16, 0.15, 0.35]
        } else {
            [0.18, 0.18, 0.16, 0.18, 0.30]
        };
        let mut x = row.left();
        for ((label, value), share) in [
            ("Elapsed", elapsed),
            ("Time left", left),
            ("Speed", speed),
            ("Files", files),
            ("Processed", bytes),
        ]
        .into_iter()
        .zip(shares)
        {
            let w = row.width() * share;
            let top = Rect::from_min_size(pos2(x, row.top()), vec2(w - 8.0, 17.0));
            let label = i18n::tr_ui(lang, label);
            mica::text_in(ui, top, label, FontId::proportional(12.0), p.sub, Align2::LEFT_CENTER);
            let bottom = Rect::from_min_size(pos2(x, row.top() + 18.0), vec2(w - 4.0, 20.0));
            mica::text_in(ui, bottom, &value, mica::semibold(value_size), p.text, Align2::LEFT_CENTER);
            x += w;
        }
    }
}

fn fmt_clock(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn progress_bar(ui: &mut egui::Ui, p: &Palette, width: f32, frac: f32, color: Color32) {
    let (bar, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(bar, Rounding::same(3.0), p.track);
    if frac > 0.0 {
        let mut done = bar;
        done.set_width((bar.width() * frac).max(6.0));
        ui.painter().rect_filled(done, Rounding::same(3.0), color);
    }
}

/// Title of a section inside a dialog.
fn section(ui: &mut egui::Ui, title: impl AsRef<str>) {
    ui.add_space(6.0);
    ui.label(RichText::new(heading_text(title.as_ref())).font(mica::semibold(13.0)));
}

/// The dialogs put these labels above or beside the control, where the colon is not needed.
fn heading_text(label: &str) -> &str {
    label.trim_end_matches([':', '：', ' ', '\u{a0}'])
}

fn settings_card(ui: &mut egui::Ui, p: &Palette, content: impl FnOnce(&mut egui::Ui)) {
    Frame::none()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.line))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(16.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            content(ui);
        });
}

/// Title on the left, control on the right.
fn settings_row(
    ui: &mut egui::Ui,
    p: &Palette,
    title: impl AsRef<str>,
    control_width: f32,
    control: impl FnOnce(&mut egui::Ui),
) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    let split = row.right() - control_width;
    let left = Rect::from_min_max(row.min, pos2(split - 12.0, row.bottom()));
    let title = heading_text(title.as_ref());
    mica::text_in(ui, left, title, FontId::proportional(14.0), p.text, Align2::LEFT_CENTER);
    let right = Rect::from_min_max(pos2(split, row.top()), row.max);
    control(&mut ui.new_child(
        UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)),
    ));
}

impl eframe::App for RustyRarApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.backdrop.active {
            [0.0; 4]
        } else {
            let p = self.palette();
            [
                p.base.r() as f32 / 255.0,
                p.base.g() as f32 / 255.0,
                p.base.b() as f32 / 255.0,
                1.0,
            ]
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Keep the window truly borderless, so a click lands on what is drawn under it.
        self.backdrop.keep_borderless();
        self.apply_theme(ctx);
        self.poll_shared();
        #[cfg(windows)]
        self.finish_drag_out(ctx);
        self.poll_open();
        self.poll_preview(ctx);
        #[cfg(target_os = "macos")]
        for action in macos_open::take_actions() {
            match action {
                macos_open::MacOsAction::OpenArchive(path) => self.open_archive(path),
                macos_open::MacOsAction::Extract { archive, target } => {
                    self.start_extract(archive, target, Vec::new(), false);
                }
                macos_open::MacOsAction::Create { output, inputs } => {
                    self.create_inputs = inputs;
                    self.show_create = true;
                    let _ = output;
                }
            }
        }
        match self.mode {
            LaunchMode::QuickExtract { .. }
            | LaunchMode::QuickCreate { .. }
            | LaunchMode::QuickTest { .. } => {
                self.draw_quick_mode(ctx);
            }
            LaunchMode::Normal(_) | LaunchMode::AddToArchive { .. } => {
                self.draw_main_ui(ctx);
            }
        }
    }
}

impl Drop for RustyRarApp {
    fn drop(&mut self) {
        cleanup_own_open_dir();
    }
}

fn main() -> eframe::Result<()> {
    // Clear the files that earlier runs opened from archives.
    cleanup_old_open_dirs();
    let mode = if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--choose-extract-folder"))
    {
        let Some(archive) = std::env::args_os().nth(2) else { return Ok(()) };
        let Some(dir) = dialogs::pick_folder_dialog(RustyRarApp::load_language(), "Select Extract Folder") else {
            return Ok(());
        };
        LaunchMode::QuickExtract {
            archive: PathBuf::from(archive),
            target: ExtractTarget::Custom(dir),
        }
    } else {
        parse_launch_mode()
    };
    let is_quick = matches!(
        mode,
        LaunchMode::QuickExtract { .. }
            | LaunchMode::QuickCreate { .. }
            | LaunchMode::QuickTest { .. }
    );
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_app_id("dev.rustyrar.app")
        .with_inner_size(if is_quick {
            [520.0, 282.0]
        } else {
            [1160.0, 720.0]
        })
        .with_min_inner_size(if is_quick {
            [440.0, 282.0]
        } else {
            [720.0, 460.0]
        })
        // On Windows the app draws the title bar and Windows paints the background (Mica).
        .with_decorations(!mica::CUSTOM_FRAME)
        .with_transparent(cfg!(windows))
        .with_resizable(true)
        .with_maximize_button(true);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            macos_open::install();
            Ok(Box::new(RustyRarApp::new(cc, mode)))
        }),
    )
}

#[derive(Debug, Clone)]
struct DisplayRow {
    display_name: String,
    full_path: String,
    is_dir: bool,
    size: u64,
    compressed_size: Option<u64>,
    ratio: Option<f64>,
    modified: Option<String>,
    method: Option<String>,
    crc32: Option<u32>,
    encrypted: bool,
}

/// Folder inside the archive that matches the typed path, or `None` if it does not exist.
fn resolve_inner_dir(input: &str, entries: &[ArchiveEntry]) -> Option<String> {
    let wanted = normalize_archive_path(input);
    if wanted.is_empty() {
        return Some(String::new());
    }
    let mut dirs = std::collections::BTreeSet::new();
    for entry in entries {
        let norm = normalize_archive_path(&entry.path);
        let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
        let take = if entry.is_dir { parts.len() } else { parts.len().saturating_sub(1) };
        let mut acc = String::new();
        for part in &parts[..take] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            dirs.insert(acc.clone());
        }
    }
    dirs.into_iter().find(|d| d.eq_ignore_ascii_case(&wanted))
}

fn normalize_archive_path(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

fn parent_dir(current_dir: &str) -> String {
    match current_dir.rsplit_once('/') {
        Some((parent, _)) => parent.to_owned(),
        None => String::new(),
    }
}

/// Single click selects one row, Ctrl+click toggles a row, Shift+click selects a range.
fn apply_row_click(
    rows: &[DisplayRow],
    idx: usize,
    shift: bool,
    toggle: bool,
    selected: &mut std::collections::BTreeSet<String>,
    anchor: &mut Option<String>,
) {
    let Some(row) = rows.get(idx) else {
        return;
    };
    let path = row.full_path.clone();
    if shift {
        let start = anchor
            .as_ref()
            .and_then(|a| rows.iter().position(|r| &r.full_path == a))
            .unwrap_or(idx);
        let (lo, hi) = if start <= idx { (start, idx) } else { (idx, start) };
        *selected = rows[lo..=hi].iter().map(|r| r.full_path.clone()).collect();
    } else if toggle {
        if !selected.remove(&path) {
            selected.insert(path.clone());
        }
        *anchor = Some(path);
    } else {
        *selected = std::iter::once(path.clone()).collect();
        *anchor = Some(path);
    }
}

/// Up/Down arrows move a single selection through the visible rows.
fn move_row_selection(
    rows: &[DisplayRow],
    delta: isize,
    selected: &mut std::collections::BTreeSet<String>,
    anchor: &mut Option<String>,
) {
    if rows.is_empty() {
        return;
    }
    let current = anchor
        .as_ref()
        .and_then(|a| rows.iter().position(|r| &r.full_path == a));
    let next = match current {
        Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
        None => 0,
    };
    if let Some(row) = rows.get(next) {
        *selected = std::iter::once(row.full_path.clone()).collect();
        *anchor = Some(row.full_path.clone());
    }
}

/// What to tell the user when the target drive could not store the Mark of the Web.
fn unmarked_warning(lang: Language, unmarked: u64) -> Option<String> {
    let key = "Files without the internet mark: {}. Windows will not warn before it opens them.";
    (unmarked > 0).then(|| i18n::trf(lang, key, &[&unmarked.to_string()]))
}

/// What the user has to know about entries that were left out or altered.
fn skipped_warning(skipped: &[SkippedEntry]) -> Option<String> {
    let first = skipped.first()?;
    let more = match skipped.len() - 1 {
        0 => String::new(),
        more => format!(" (+{more})"),
    };
    Some(format!("{}: {}{more}", rustyrar_core::visible_name(&first.path), first.reason))
}

/// Files that were extracted before an error or a cancel can remain, so both texts are needed.
fn add_warning(message: String, warning: Option<String>) -> String {
    match warning {
        Some(warning) => format!("{message}. {warning}"),
        None => message,
    }
}

fn build_dir_view(entries: &[ArchiveEntry], current_dir: &str, filter_lower: &str) -> Vec<DisplayRow> {
    if !filter_lower.is_empty() {
        let mut out: Vec<DisplayRow> = entries
            .iter()
            .filter(|e| {
                // The list shows hidden marks as "[U+202E]", so that text must be found as well.
                e.path.to_lowercase().contains(filter_lower)
                    || rustyrar_core::visible_name(&e.path).to_lowercase().contains(filter_lower)
            })
            .map(|e| {
                let norm = normalize_archive_path(&e.path);
                DisplayRow {
                    display_name: norm.clone(),
                    full_path: norm,
                    is_dir: e.is_dir,
                    size: e.size,
                    compressed_size: e.compressed_size,
                    ratio: e.ratio,
                    modified: e.modified.clone(),
                    method: e.method.clone(),
                    crc32: e.crc32,
                    encrypted: e.encrypted,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
        });
        return out;
    }

    let prefix = if current_dir.is_empty() {
        String::new()
    } else {
        format!("{current_dir}/")
    };

    let mut folders: std::collections::BTreeMap<String, DisplayRow> =
        std::collections::BTreeMap::new();
    let mut files: Vec<DisplayRow> = Vec::new();

    for e in entries {
        let norm = normalize_archive_path(&e.path);
        if norm.is_empty() {
            continue;
        }
        let rest = if prefix.is_empty() {
            norm.as_str()
        } else if let Some(r) = norm.strip_prefix(&prefix) {
            r
        } else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }

        if let Some((dir_name, _)) = rest.split_once('/') {
            let full = if prefix.is_empty() {
                dir_name.to_owned()
            } else {
                format!("{prefix}{dir_name}")
            };
            folders.entry(dir_name.to_lowercase()).or_insert_with(|| DisplayRow {
                display_name: dir_name.to_owned(),
                full_path: full,
                is_dir: true,
                size: 0,
                compressed_size: None,
                ratio: None,
                modified: None,
                method: None,
                crc32: None,
                encrypted: false,
            });
        } else if e.is_dir {
            let full = if prefix.is_empty() {
                rest.to_owned()
            } else {
                format!("{prefix}{rest}")
            };
            let entry = folders.entry(rest.to_lowercase()).or_insert_with(|| DisplayRow {
                display_name: rest.to_owned(),
                full_path: full.clone(),
                is_dir: true,
                size: 0,
                compressed_size: None,
                ratio: None,
                modified: None,
                method: None,
                crc32: e.crc32,
                encrypted: e.encrypted,
            });
            entry.modified = e.modified.clone().or_else(|| entry.modified.clone());
            entry.method = e.method.clone().or_else(|| entry.method.clone());
            entry.encrypted |= e.encrypted;
        } else {
            files.push(DisplayRow {
                display_name: rest.to_owned(),
                full_path: norm,
                is_dir: false,
                size: e.size,
                compressed_size: e.compressed_size,
                ratio: e.ratio,
                modified: e.modified.clone(),
                method: e.method.clone(),
                crc32: e.crc32,
                encrypted: e.encrypted,
            });
        }
    }

    let mut out: Vec<DisplayRow> = folders.into_values().collect();
    files.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));
    out.extend(files);
    out
}

#[cfg(test)]
mod followup_tests {
    use super::*;

    fn entry(path: &str, is_dir: bool) -> ArchiveEntry {
        ArchiveEntry {
            path: path.to_owned(),
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            parent: String::new(),
            is_dir,
            size: 0,
            compressed_size: None,
            ratio: None,
            modified: None,
            encrypted: false,
            method: None,
            crc32: None,
        }
    }

    #[test]
    fn inner_dir_resolves_typed_path() {
        let entries = vec![
            entry("docs", true),
            entry("docs/readme.txt", false),
            entry("src/main.rs", false),
        ];
        assert_eq!(resolve_inner_dir("", &entries), Some(String::new()));
        assert_eq!(resolve_inner_dir("docs", &entries), Some("docs".to_owned()));
        assert_eq!(resolve_inner_dir("/DOCS/", &entries), Some("docs".to_owned()));
        assert_eq!(resolve_inner_dir("src", &entries), Some("src".to_owned()));
        // File paths are not folders.
        assert_eq!(resolve_inner_dir("docs/readme.txt", &entries), None);
        assert_eq!(resolve_inner_dir("missing", &entries), None);
    }

    #[test]
    fn custom_split_size_uses_number_and_unit() {
        assert_eq!(split_size_bytes("100", SplitUnit::Mb), Ok(100 * 1024 * 1024));
        assert_eq!(split_size_bytes("1,5", SplitUnit::Gb), Ok(1_610_612_736));
        assert_eq!(split_size_bytes("4", SplitUnit::Kb), Ok(4096));
        assert!(split_size_bytes("1", SplitUnit::Kb).is_err());
        assert!(split_size_bytes("abc", SplitUnit::Mb).is_err());
        assert!(split_size_bytes("0", SplitUnit::Mb).is_err());
    }

    #[test]
    fn attributes_column_shows_known_flags() {
        let mut row = DisplayRow {
            display_name: "a.txt".to_owned(),
            full_path: "a.txt".to_owned(),
            is_dir: false,
            size: 1,
            compressed_size: None,
            ratio: None,
            modified: None,
            method: None,
            crc32: None,
            encrypted: false,
        };
        assert_eq!(RustyRarApp::row_values(Language::En, &row)[7], "");
        row.encrypted = true;
        assert_eq!(RustyRarApp::row_values(Language::En, &row)[7], "E");
        row.is_dir = true;
        assert_eq!(RustyRarApp::row_values(Language::En, &row)[7], "D E");
        row.encrypted = false;
        assert_eq!(RustyRarApp::row_values(Language::En, &row)[7], "D");
    }
}

#[cfg(test)]
mod dir_view_tests {
    use super::*;

    fn mk(path: &str, is_dir: bool, size: u64) -> ArchiveEntry {
        ArchiveEntry {
            path: path.to_owned(),
            name: path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned(),
            is_dir,
            size,
            compressed_size: (!is_dir).then_some(size / 2),
            ratio: (!is_dir).then_some(50.0),
            modified: Some("2026-11-20T16:10:00".to_owned()),
            method: Some(if is_dir { "Stored" } else { "Deflated" }.to_owned()),
            encrypted: false,
            parent: String::new(),
            crc32: None,
        }
    }

    #[test]
    fn root_shows_only_top_level_and_synthesizes_virtual_dirs() {
        let entries = vec![
            mk("TryLook.app/Contents/MacOS/app", false, 100),
            mk("TryLook.app/Contents/Info.plist", false, 20),
            mk("README.md", false, 10),
        ];
        let rows = build_dir_view(&entries, "", "");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].is_dir);
        assert_eq!(rows[0].display_name, "TryLook.app");
        assert!(!rows[1].is_dir);
        assert_eq!(rows[1].display_name, "README.md");
    }

    #[test]
    fn subfolder_shows_direct_children_folders_first() {
        let entries = vec![
            mk("TryLook.app/Contents/", true, 0),
            mk("TryLook.app/Contents/MacOS/app", false, 100),
            mk("TryLook.app/Contents/Resources/icon.icns", false, 40),
            mk("TryLook.app/Contents/Info.plist", false, 20),
            mk("README.md", false, 10),
        ];
        let rows = build_dir_view(&entries, "TryLook.app/Contents", "");
        let names: Vec<&str> = rows.iter().map(|r| r.display_name.as_str()).collect();
        assert_eq!(names, vec!["MacOS", "Resources", "Info.plist"]);
    }

    #[test]
    fn finder_launch_flags_are_skipped() {
        assert!(is_launch_flag(std::ffi::OsStr::new("-psn_0_123456")));
        assert!(is_launch_flag(std::ffi::OsStr::new("-AppleLanguages")));
        assert!(is_launch_flag(std::ffi::OsStr::new("--to-folder")));
        assert!(!is_launch_flag(std::ffi::OsStr::new("-notes.zip")));
        assert!(!is_launch_flag(std::ffi::OsStr::new("photo one.zip")));
    }

    #[test]
    fn first_existing_path_skips_flags_and_finds_the_file() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let args = vec![
            std::ffi::OsString::from("-psn_0_42"),
            std::ffi::OsString::from("-AppleLanguages"),
            std::ffi::OsString::from("(en)"),
            manifest.clone().into_os_string(),
        ];
        assert_eq!(first_existing_path(&args), Some(manifest));

        let missing = vec![
            std::ffi::OsString::from("-psn_0_42"),
            std::ffi::OsString::from("no-such-file.zip"),
        ];
        assert_eq!(first_existing_path(&missing), None);
    }

    #[test]
    fn click_select_toggle_and_range() {
        let rows = build_dir_view(
            &[
                mk("a.txt", false, 1),
                mk("b.txt", false, 2),
                mk("c.txt", false, 3),
            ],
            "",
            "",
        );
        let mut selected = std::collections::BTreeSet::new();
        let mut anchor = None;
        apply_row_click(&rows, 0, false, false, &mut selected, &mut anchor);
        assert_eq!(selected.iter().cloned().collect::<Vec<_>>(), vec!["a.txt"]);
        apply_row_click(&rows, 2, true, false, &mut selected, &mut anchor);
        assert_eq!(selected.len(), 3);
        apply_row_click(&rows, 1, false, true, &mut selected, &mut anchor);
        assert!(!selected.contains("b.txt"));
        assert!(selected.contains("a.txt"));
        apply_row_click(&rows, 0, false, false, &mut selected, &mut anchor);
        assert_eq!(selected.len(), 1);
    }

    #[test]
    fn arrow_keys_move_the_selection() {
        let rows = build_dir_view(
            &[mk("a.txt", false, 1), mk("b.txt", false, 2)],
            "",
            "",
        );
        let mut selected = std::collections::BTreeSet::new();
        let mut anchor = None;
        move_row_selection(&rows, 1, &mut selected, &mut anchor);
        assert!(selected.contains("a.txt"));
        move_row_selection(&rows, 1, &mut selected, &mut anchor);
        assert!(selected.contains("b.txt"));
        move_row_selection(&rows, 1, &mut selected, &mut anchor);
        assert_eq!(selected.len(), 1);
        assert!(selected.contains("b.txt"));
        move_row_selection(&rows, -1, &mut selected, &mut anchor);
        assert!(selected.contains("a.txt"));
    }

    #[test]
    fn filter_searches_across_all_levels() {
        let entries = vec![
            mk("TryLook.app/Contents/Resources/icon.icns", false, 40),
            mk("README.md", false, 10),
        ];
        let rows = build_dir_view(&entries, "TryLook.app", "icon");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].display_name, "TryLook.app/Contents/Resources/icon.icns");
    }

    #[test]
    fn filter_finds_disguised_names_as_they_are_shown() {
        let entries = vec![mk("invoice\u{202E}fdp.exe", false, 1), mk("README.md", false, 1)];
        for filter in ["[u+202e]", "invoice[u+202e]fdp.exe", "\u{202E}fdp"] {
            let rows = build_dir_view(&entries, "", filter);
            assert_eq!(rows.len(), 1, "{filter}");
            assert_eq!(rows[0].full_path, "invoice\u{202E}fdp.exe");
        }
    }

    #[test]
    fn skipped_entries_are_shown() {
        let entry = |path: &str| SkippedEntry { path: path.to_owned(), reason: "why".to_owned() };
        assert_eq!(skipped_warning(&[]), None);
        assert_eq!(skipped_warning(&[entry("NUL")]).unwrap(), "NUL: why");
        let two = [entry("a\u{202E}b"), entry("c")];
        assert_eq!(skipped_warning(&two).unwrap(), "a[U+202E]b: why (+1)");
    }

    #[test]
    fn an_error_keeps_the_warning_about_unmarked_files() {
        let text = |unmarked| add_warning("disk full".to_owned(), unmarked_warning(Language::En, unmarked));
        assert_eq!(text(0), "disk full");
        assert!(text(2).starts_with("disk full. Files without the internet mark: 2."));
    }

    #[test]
    fn cancelled_job_keeps_the_source() {
        let (_tmp, sources, sum) = finished_job(Vec::new());
        let delete = |cancel: &CancelToken| {
            RustyRarApp::delete_sources(&sources, &sum, cancel, Language::En)
        };
        let file = sum.output_path.with_file_name("a.txt");

        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(delete(&cancel), Err(SOURCE_KEPT.to_owned()));
        assert!(file.exists());

        assert_eq!(delete(&CancelToken::new()), Ok(()));
        assert!(!file.exists());
        assert!(sum.output_path.exists());
        // It is gone now, so there is something to tell.
        assert!(delete(&CancelToken::new()).unwrap_err().starts_with(SOURCE_KEPT));
    }

    /// Something that is not in the archive, or not as it is on the disk, must not be lost.
    #[test]
    fn a_job_with_notes_keeps_the_source() {
        let note = |path: &str| SkippedEntry {
            path: path.to_owned(),
            reason: "not a regular file".to_owned(),
        };
        let (_tmp, sources, sum) = finished_job(vec![note("pipe"), note("socket")]);
        let file = sum.output_path.with_file_name("a.txt");
        let cancelled = CancelToken::new();
        cancelled.cancel();
        for cancel in [CancelToken::new(), cancelled] {
            for lang in [Language::En, Language::ZhHant] {
                let error = RustyRarApp::delete_sources(&sources, &sum, &cancel, lang).unwrap_err();
                assert_eq!(
                    error,
                    format!("{} pipe: not a regular file (+1)", i18n::tr_ui(lang, SOURCE_KEPT))
                );
                assert!(file.exists());
                assert!(stays_visible(&error, lang));
            }
        }
        assert_eq!(source_kept(&[], &CancelToken::new(), Language::En), None);
    }

    /// A job that has made "a.zip" from "a.txt" in a temporary folder, with these notes.
    fn finished_job(skipped: Vec<SkippedEntry>) -> (tempfile::TempDir, Sources, OperationSummary) {
        let tmp = tempfile::tempdir().unwrap();
        let (file, output_path) = (tmp.path().join("a.txt"), tmp.path().join("a.zip"));
        std::fs::write(&file, "data").unwrap();
        let opts = CreateOptions {
            inputs: vec![file],
            output_path,
            ..Default::default()
        };
        let cancel = CancelToken::new();
        let sources =
            Sources::record(&opts.inputs, &opts.output_path, opts.format, false, &cancel).unwrap();
        let mut sum = create_archive(&opts, &ProgressTracker::noop("t"), &cancel).unwrap();
        sum.skipped = skipped;
        (tmp, sources, sum)
    }
}

#[cfg(test)]
mod zip_bomb_tests {
    use rustyrar_core::{zip_bomb_ratio, ArchiveListing, ArchiveFormat};
    use std::path::PathBuf;

    fn listing(archive_size: u64, total_uncompressed: u64) -> ArchiveListing {
        ArchiveListing {
            archive_path: PathBuf::from("test.zip"),
            format: ArchiveFormat::Zip,
            format_label: "ZIP".into(),
            archive_size,
            volume_count: 1,
            total_uncompressed,
            total_compressed: archive_size,
            entry_count: 1,
            folder_count: 0,
            has_encrypted_entries: false,
            name_encoding: None,
            entries: Vec::new(),
        }
    }

    #[test]
    fn below_ratio_returns_none() {
        assert!(zip_bomb_ratio(&listing(2 * 1024 * 1024, 100 * 1024 * 1024)).is_none());
    }

    #[test]
    fn below_size_returns_none() {
        assert!(zip_bomb_ratio(&listing(1024 * 1024, 100 * 1024 * 1024 / 2)).is_none());
    }

    #[test]
    fn bomb_returns_ratio() {
        assert_eq!(zip_bomb_ratio(&listing(1024 * 1024, 200 * 1024 * 1024)), Some(200));
    }

    #[test]
    fn zero_archive_size_does_not_panic() {
        assert_eq!(zip_bomb_ratio(&listing(0, 100 * 1024 * 1024)), Some(100 * 1024 * 1024));
    }
}
