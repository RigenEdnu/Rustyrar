pub mod detect;
pub mod formats;
pub mod model;
pub mod ops;
pub mod preview;
pub mod progress;
pub mod security;
pub mod volume;
mod zone_mark;

use thiserror::Error;

pub use detect::{archive_folder_stem, detect_by_extension, detect_format};
pub use model::{
    ArchiveEntry, ArchiveFormat, ArchiveListing, CompressionLevel, CreateOptions, ExtractOptions,
    ExtractTarget, NameEncoding, OperationSummary, PreviewContent, SkippedEntry,
    TestSummary,
};
pub use ops::{
    add_entries_to_archive, create_archive, extract_archive, list_archive, list_archive_with,
    preview_entry, preview_entry_with, resolve_extract_destination, save_with_utf8_names,
    test_archive, zip_bomb_ratio,
};
pub use progress::{CancelToken, MIN_EVENT_GAP, ProgressEvent, ProgressTracker};
pub use security::{
    has_hidden_direction, normalize_archive_entry_path, sanitize_extract_path, visible_name,
};
pub use volume::{
    MIN_VOLUME_SIZE, MultiVolumeReader, MultiVolumeWriter, VolumeKind, VolumeSet,
    format_volume_size, parse_volume_size, resolve_volume_set, strip_split_output_suffix,
    strip_volume_suffix,
};

/// The name of every thread that this crate starts.
pub const THREAD_NAME: &str = "rustyrar";

#[derive(Debug, Error)]
pub enum RustyRarError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("7z archive error: {0}")]
    SevenZ(String),

    #[error("RAR archive error: {0}")]
    Rar(String),

    #[error("unsupported archive format: {0}")]
    UnsupportedFormat(String),

    #[error("unsafe path blocked (Zip-Slip protection) for entry '{entry}': {reason}")]
    UnsafePath { entry: String, reason: String },

    #[error("password required to open or extract this archive")]
    PasswordRequired,

    #[error("incorrect password for encrypted archive")]
    InvalidPassword,

    #[error("entry not found inside archive: {0}")]
    EntryNotFound(String),

    #[error("destination file already exists: {0}")]
    AlreadyExists(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("operation cancelled by user")]
    Cancelled,

    #[error("{0}")]
    Other(String),
}
