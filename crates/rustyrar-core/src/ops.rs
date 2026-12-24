use std::path::{Path, PathBuf};

use crate::detect::{archive_folder_stem, detect_format};
use crate::formats::{rar_fmt, sevenz_fmt, tar_fmt, zip_fmt, zstd_fmt};
use crate::model::{
    ArchiveFormat, ArchiveListing, CreateOptions, ExtractOptions, ExtractTarget, OperationSummary,
    PreviewContent, TestSummary,
};
use crate::progress::{CancelToken, ProgressTracker};
use crate::RustyRarError;

/// Inspect an archive's contents without extracting it to disk.
pub fn list_archive(
    archive_path: &Path,
    password: Option<&str>,
) -> Result<ArchiveListing, RustyRarError> {
    let format = detect_format(archive_path)?;
    match format {
        ArchiveFormat::Zip => zip_fmt::list_zip(archive_path, password),
        ArchiveFormat::SevenZ => sevenz_fmt::list_7z(archive_path, password),
        ArchiveFormat::Rar => rar_fmt::list_rar(archive_path, password),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::Gz => tar_fmt::list_tar(archive_path, format),
        ArchiveFormat::Zst => zstd_fmt::list_zst(archive_path),
    }
}

/// Resolve the effective output directory for `ExtractTarget`.
pub fn resolve_extract_destination(archive_path: &Path, target: &ExtractTarget) -> PathBuf {
    let parent = archive_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match target {
        ExtractTarget::Here => parent.to_path_buf(),
        ExtractTarget::ToFolder => parent.join(archive_folder_stem(archive_path)),
        ExtractTarget::Custom(path) => path.clone(),
    }
}

/// Each format wraps the reader and writer errors in its own way, so a cancelled operation is
/// reported as `Cancelled` here, for all of them.
fn cancelled_or<T>(
    result: Result<T, RustyRarError>,
    cancel: &CancelToken,
) -> Result<T, RustyRarError> {
    match result {
        Err(_) if cancel.is_cancelled() => Err(RustyRarError::Cancelled),
        other => other,
    }
}

/// Extract an archive (full or selected entries) with Zip-Slip protection, progress tracking,
/// and cooperative cancellation.
pub fn extract_archive(
    opts: &ExtractOptions,
    threads: usize,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    let format = detect_format(&opts.archive_path)?;
    let dest_dir = resolve_extract_destination(&opts.archive_path, &opts.target);
    let pw = opts.password.as_deref().filter(|s| !s.is_empty());

    let result = match format {
        ArchiveFormat::Zip => zip_fmt::extract_zip(
            &opts.archive_path,
            &dest_dir,
            pw,
            &opts.selected_entries,
            opts.overwrite,
            threads,
            tracker,
            cancel,
        ),
        ArchiveFormat::SevenZ => sevenz_fmt::extract_7z(
            &opts.archive_path,
            &dest_dir,
            pw,
            &opts.selected_entries,
            opts.overwrite,
            tracker,
            cancel,
        ),
        ArchiveFormat::Rar => rar_fmt::extract_rar(
            &opts.archive_path,
            &dest_dir,
            pw,
            &opts.selected_entries,
            opts.overwrite,
            tracker,
            cancel,
        ),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::Gz => tar_fmt::extract_tar(
            &opts.archive_path,
            &dest_dir,
            format,
            &opts.selected_entries,
            opts.overwrite,
            tracker,
            cancel,
        ),
        ArchiveFormat::Zst => zstd_fmt::extract_zst(
            &opts.archive_path,
            &dest_dir,
            opts.overwrite,
            tracker,
            cancel,
        ),
    };
    cancelled_or(result, cancel)
}

/// Create an archive (`.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.zst`, `.gz`, `.zst`) with optional
/// compression levels, multi-threading, and AES-256 encryption (`.zip` / `.7z`).
pub fn create_archive(
    opts: &CreateOptions,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    if !opts.format.supports_create() {
        return Err(RustyRarError::UnsupportedFormat(format!(
            "creating {} archives is not supported",
            opts.format.label()
        )));
    }
    let pw = opts.password.as_deref().filter(|s| !s.is_empty());
    if pw.is_some() && !opts.format.supports_encryption() {
        return Err(RustyRarError::InvalidInput(format!(
            "{} format does not support AES-256 encryption; choose ZIP or 7Z",
            opts.format.label()
        )));
    }

    let result = match opts.format {
        ArchiveFormat::Zip => zip_fmt::create_zip(
            &opts.inputs,
            &opts.output_path,
            opts.level,
            pw,
            opts.threads,
            tracker,
            cancel,
        ),
        ArchiveFormat::SevenZ => sevenz_fmt::create_7z(
            &opts.inputs,
            &opts.output_path,
            opts.level,
            pw,
            tracker,
            cancel,
        ),
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::Gz => tar_fmt::create_tar_or_gz(
            &opts.inputs,
            &opts.output_path,
            opts.format,
            opts.level,
            tracker,
            cancel,
        ),
        ArchiveFormat::Zst | ArchiveFormat::TarZst => zstd_fmt::create_zst(
            &opts.inputs,
            &opts.output_path,
            opts.format,
            opts.level,
            opts.threads,
            tracker,
            cancel,
        ),
        ArchiveFormat::Rar | ArchiveFormat::TarXz | ArchiveFormat::TarBz2 => {
            Err(RustyRarError::UnsupportedFormat(format!(
                "creating {} archives is not supported",
                opts.format.label()
            )))
        }
    };
    cancelled_or(result, cancel)
}

/// Verify archive readability, path safety, and decompression checksums without writing files.
pub fn test_archive(
    archive_path: &Path,
    password: Option<&str>,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    let format = detect_format(archive_path)?;
    let pw = password.filter(|s| !s.is_empty());
    let result = match format {
        ArchiveFormat::Zip => zip_fmt::test_zip(archive_path, pw, tracker, cancel),
        ArchiveFormat::SevenZ => sevenz_fmt::test_7z(archive_path, pw, tracker, cancel),
        ArchiveFormat::Rar => rar_fmt::test_rar(archive_path, pw, tracker, cancel),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::Gz => tar_fmt::test_tar(archive_path, format, tracker, cancel),
        ArchiveFormat::Zst => zstd_fmt::test_zst(archive_path, tracker, cancel),
    };
    cancelled_or(result, cancel)
}

/// Read an archive entry into memory (bounded to preview caps) for in-app text/code/image preview.
pub fn preview_entry(
    archive_path: &Path,
    entry_path: &str,
    password: Option<&str>,
) -> Result<PreviewContent, RustyRarError> {
    let format = detect_format(archive_path)?;
    let pw = password.filter(|s| !s.is_empty());
    match format {
        ArchiveFormat::Zip => zip_fmt::preview_zip(archive_path, entry_path, pw),
        ArchiveFormat::SevenZ => sevenz_fmt::preview_7z(archive_path, entry_path, pw),
        ArchiveFormat::Rar => rar_fmt::preview_rar(archive_path, entry_path, pw),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::Gz => tar_fmt::preview_tar_or_gz(archive_path, format, entry_path),
        ArchiveFormat::Zst => zstd_fmt::preview_zst(archive_path, entry_path),
    }
}
