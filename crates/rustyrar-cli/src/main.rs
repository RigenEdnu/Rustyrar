mod interrupt;

use clap::{Parser, Subcommand, ValueEnum};
use rustyrar_core::{
    ArchiveFormat, ArchiveListing, CancelToken, CompressionLevel, CreateOptions, ExtractOptions,
    ExtractTarget, NameEncoding, ProgressTracker, RustyRarError, SkippedEntry,
    create_archive, detect_by_extension,
    extract_archive, has_hidden_direction, list_archive_with, parse_volume_size,
    preview_entry_with, save_with_utf8_names, test_archive, visible_name, zip_bomb_ratio,
};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "rustyrar",
    author,
    version,
    about = "RustyRAR — fast, memory-safe, multi-threaded archive utility",
    after_help = "Author: Sujalx7 — https://github.com/Sujalx77"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Copy, Clone, ValueEnum)]
enum CliFormat {
    Zip,
    #[value(name = "7z")]
    SevenZ,
    Tar,
    #[value(name = "tar-gz", alias = "tgz")]
    TarGz,
    #[value(name = "tar-zst", alias = "tzst")]
    TarZst,
    Gz,
    Zst,
}

impl From<CliFormat> for ArchiveFormat {
    fn from(value: CliFormat) -> Self {
        match value {
            CliFormat::Zip => ArchiveFormat::Zip,
            CliFormat::SevenZ => ArchiveFormat::SevenZ,
            CliFormat::Tar => ArchiveFormat::Tar,
            CliFormat::TarGz => ArchiveFormat::TarGz,
            CliFormat::TarZst => ArchiveFormat::TarZst,
            CliFormat::Gz => ArchiveFormat::Gz,
            CliFormat::Zst => ArchiveFormat::Zst,
        }
    }
}

#[derive(Copy, Clone, ValueEnum)]
enum CliLevel {
    Store,
    Fast,
    Normal,
    Maximum,
}

impl From<CliLevel> for CompressionLevel {
    fn from(value: CliLevel) -> Self {
        match value {
            CliLevel::Store => CompressionLevel::Store,
            CliLevel::Fast => CompressionLevel::Fast,
            CliLevel::Normal => CompressionLevel::Normal,
            CliLevel::Maximum => CompressionLevel::Maximum,
        }
    }
}

/// Encoding of ZIP entry names that are not marked as UTF-8
#[derive(Copy, Clone, Default, ValueEnum)]
enum CliEncoding {
    #[default]
    Auto,
    #[value(name = "utf-8", alias = "utf8")]
    Utf8,
    Big5,
    /// Big5 with the Unicode-At-On characters (Unicode 補完計畫)
    Big5Uao,
    Gbk,
    #[value(alias = "sjis")]
    ShiftJis,
    EucKr,
    Cp866,
    Cp437,
}

impl From<CliEncoding> for NameEncoding {
    fn from(value: CliEncoding) -> Self {
        match value {
            CliEncoding::Auto => NameEncoding::Auto,
            CliEncoding::Utf8 => NameEncoding::Utf8,
            CliEncoding::Big5 => NameEncoding::Big5,
            CliEncoding::Big5Uao => NameEncoding::Big5Uao,
            CliEncoding::Gbk => NameEncoding::Gbk,
            CliEncoding::ShiftJis => NameEncoding::ShiftJis,
            CliEncoding::EucKr => NameEncoding::EucKr,
            CliEncoding::Cp866 => NameEncoding::Cp866,
            CliEncoding::Cp437 => NameEncoding::Cp437,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// List archive entries without extracting
    List {
        archive: PathBuf,
        #[arg(short, long)]
        password: Option<String>,
        #[arg(long)]
        json: bool,
        /// Encoding of ZIP names that are not marked as UTF-8
        #[arg(long, value_enum, default_value_t)]
        encoding: CliEncoding,
    },
    /// Create a new archive (.zip, .7z, .tar, .tar.gz, .tar.zst, .gz, .zst)
    Create {
        output: PathBuf,
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        #[arg(short, long, value_enum)]
        format: Option<CliFormat>,
        #[arg(short, long, value_enum, default_value_t = CliLevel::Normal)]
        level: CliLevel,
        #[arg(short, long)]
        password: Option<String>,
        #[arg(short = 'j', long, default_value_t = 0)]
        threads: usize,
        /// Split archive into fixed-size volumes (e.g. 10M, 100MB, 700M, 4G) producing .001, .002, ...
        #[arg(short = 'v', long = "split", value_name = "SIZE")]
        split: Option<String>,
    },
    /// Extract an archive (.zip, .rar, .7z, .tar, .tar.gz, .gz, .zst, or multi-volume .001 / .part1.rar)
    Extract {
        archive: PathBuf,
        /// Extract directly beside the archive
        #[arg(long, conflicts_with_all = ["to_folder", "output"])]
        here: bool,
        /// Extract into a subfolder named after the archive
        #[arg(long, conflicts_with_all = ["here", "output"])]
        to_folder: bool,
        /// Extract into a custom directory
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Optional specific archive entries to extract
        #[arg(long = "entry")]
        entries: Vec<String>,
        #[arg(short, long)]
        password: Option<String>,
        #[arg(long)]
        overwrite: bool,
        #[arg(short = 'j', long, default_value_t = 0)]
        threads: usize,
        /// Allow extracting archives with extreme compression ratios
        #[arg(long)]
        allow_large: bool,
        /// Encoding of ZIP names that are not marked as UTF-8
        #[arg(long, value_enum, default_value_t)]
        encoding: CliEncoding,
    },
    /// Save a copy of a ZIP archive with every name stored as UTF-8, without recompressing
    Utf8Names {
        archive: PathBuf,
        /// The copy to write; it must not exist yet
        output: PathBuf,
        #[arg(long, value_enum, default_value_t)]
        encoding: CliEncoding,
    },
    /// Verify archive integrity and checksums
    Test {
        archive: PathBuf,
        #[arg(short, long)]
        password: Option<String>,
    },
    /// Preview a text, code, or image entry inside an archive
    Preview {
        archive: PathBuf,
        entry: String,
        #[arg(short, long)]
        password: Option<String>,
        #[arg(long)]
        json: bool,
        /// Encoding of ZIP names that are not marked as UTF-8
        #[arg(long, value_enum, default_value_t)]
        encoding: CliEncoding,
    },
}

/// As shells give it for a program that Ctrl-C has ended.
const CANCELLED: u8 = 130;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cancel = CancelToken::new();
    // A preview and a list cannot be cancelled, and they write nothing.
    if !matches!(cli.command, Commands::Preview { .. } | Commands::List { .. }) {
        interrupt::cancel_on_signal(&cancel);
    }

    match run(cli, &cancel) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("\nrustyrar error: {err}");
            let is_cancelled = matches!(err.downcast_ref(), Some(RustyRarError::Cancelled));
            if is_cancelled { ExitCode::from(CANCELLED) } else { ExitCode::FAILURE }
        }
    }
}

fn run(cli: Cli, cancel: &CancelToken) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Commands::List {
            archive,
            password,
            json,
            encoding,
        } => {
            let listing = list_archive_with(&archive, password.as_deref(), encoding.into())?;
            warn_hidden_direction(&listing);
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else {
                println!(
                    "{} ({}) — {} files, {} folders, {} uncompressed",
                    listing.archive_path.display(),
                    listing.format_label,
                    listing.entry_count,
                    listing.folder_count,
                    human_bytes(listing.total_uncompressed)
                );
                println!("{:<12} {:<12} {:<8} {:<5} {}", "Size", "Packed", "Ratio", "Enc", "Path");
                for e in listing.entries {
                    let size = if e.is_dir {
                        "<DIR>".to_owned()
                    } else {
                        human_bytes(e.size)
                    };
                    let packed = e
                        .compressed_size
                        .map(human_bytes)
                        .unwrap_or_else(|| "-".to_owned());
                    let ratio = e
                        .ratio
                        .map(|r| format!("{r:.1}%"))
                        .unwrap_or_else(|| "-".to_owned());
                    let enc = if e.encrypted { "AES" } else { "-" };
                    println!("{size:<12} {packed:<12} {ratio:<8} {enc:<5} {}", visible_name(&e.path));
                }
            }
        }
        Commands::Create {
            output,
            inputs,
            format,
            level,
            password,
            threads,
            split,
        } => {
            let resolved_fmt = match format {
                Some(f) => f.into(),
                None => detect_by_extension(&output)?,
            };
            let volume_size = match split.as_deref() {
                Some(raw) => Some(parse_volume_size(raw)?),
                None => None,
            };
            let tracker = make_cli_tracker("create");
            let opts = CreateOptions {
                inputs,
                output_path: output,
                format: resolved_fmt,
                level: level.into(),
                password,
                threads,
                volume_size,
                overwrite: true,
            };
            let summary = create_archive(&opts, &tracker, cancel)?;
            eprintln!();
            print_skipped(&summary.skipped);
            let vol_note = if summary.volume_count > 1 {
                format!(" [{} volumes]", summary.volume_count)
            } else {
                String::new()
            };
            println!(
                "Created {}{} ({}) — {} files ({}) in {} ms ({:.2} MB/s)",
                summary.output_path.display(),
                vol_note,
                summary.format.label(),
                summary.files_processed,
                human_bytes(summary.bytes_processed),
                summary.elapsed_ms,
                summary.average_speed_mb_s
            );
        }
        Commands::Extract {
            archive,
            here,
            to_folder,
            output,
            entries,
            password,
            overwrite,
            threads,
            allow_large,
            encoding,
        } => {
            let target = if let Some(dir) = output {
                ExtractTarget::Custom(dir)
            } else if here {
                ExtractTarget::Here
            } else if to_folder {
                ExtractTarget::ToFolder
            } else {
                ExtractTarget::ToFolder
            };
            if !allow_large {
                if let Ok(listing) = list_archive_with(&archive, password.as_deref(), encoding.into()) {
                    warn_hidden_direction(&listing);
                    if let Some(ratio) = zip_bomb_ratio(&listing) {
                        return Err(format!(
                            "Possible zip bomb: compression ratio {}:{} ({} uncompressed). Use --allow-large to proceed.",
                            ratio, 1, human_bytes(listing.total_uncompressed)
                        )
                        .into());
                    }
                }
            }
            let tracker = make_cli_tracker("extract");
            let opts = ExtractOptions {
                archive_path: archive,
                target,
                password,
                selected_entries: entries,
                overwrite,
                name_encoding: encoding.into(),
            };
            let result = extract_archive(&opts, threads, &tracker, cancel);
            eprintln!();
            // Before the error: files that were extracted before it can remain.
            warn_unmarked(&tracker);
            let summary = result?;
            println!(
                "Extracted to {} ({}) — {} files ({}) in {} ms ({:.2} MB/s)",
                summary.output_path.display(),
                summary.format.label(),
                summary.files_processed,
                human_bytes(summary.bytes_processed),
                summary.elapsed_ms,
                summary.average_speed_mb_s
            );
        }
        Commands::Utf8Names {
            archive,
            output,
            encoding,
        } => {
            let tracker = make_cli_tracker("copy");
            let summary =
                save_with_utf8_names(&archive, &output, encoding.into(), false, &tracker, cancel)?;
            eprintln!();
            warn_unmarked(&tracker);
            println!(
                "Saved {} — {} entries in {} ms",
                summary.output_path.display(),
                summary.files_processed,
                summary.elapsed_ms
            );
        }
        Commands::Test { archive, password } => {
            let tracker = make_cli_tracker("test");
            let summary = test_archive(&archive, password.as_deref(), &tracker, cancel)?;
            eprintln!();
            println!(
                "Verified {} ({}) — {} files ({}) OK in {} ms",
                summary.archive_path.display(),
                summary.format.label(),
                summary.files_tested,
                human_bytes(summary.bytes_verified),
                summary.elapsed_ms
            );
        }
        Commands::Preview {
            archive,
            entry,
            password,
            json,
            encoding,
        } => {
            let content = preview_entry_with(&archive, &entry, password.as_deref(), encoding.into())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&content)?);
            } else {
                match content {
                    rustyrar_core::PreviewContent::Text { text, language, .. } => {
                        println!("--- [{language}] {entry} ---\n{text}");
                    }
                    rustyrar_core::PreviewContent::Image { mime, size, .. } => {
                        println!("Image ({mime}, {})", human_bytes(size));
                    }
                    rustyrar_core::PreviewContent::Binary {
                        size,
                        hex_head,
                        message,
                    } => {
                        println!("{message} ({})\n{hex_head}", human_bytes(size));
                    }
                }
            }
        }
    };
    Ok(())
}

/// What was skipped or altered is no failure, but the user has to know.
fn print_skipped(skipped: &[SkippedEntry]) {
    for entry in skipped {
        eprintln!("note: {}: {}", visible_name(&entry.path), entry.reason);
    }
}

/// Names with hidden direction marks can show a false file type.
fn warn_hidden_direction(listing: &ArchiveListing) {
    let count = listing.entries.iter().filter(|e| has_hidden_direction(&e.path)).count();
    if count > 0 {
        eprintln!(
            "warning: file names with hidden direction marks: {count}. Check the real file type before you open them."
        );
    }
}

fn warn_unmarked(tracker: &ProgressTracker) {
    if tracker.unmarked_files() > 0 {
        eprintln!(
            "warning: files without the internet mark: {}. Windows will not warn before it opens them.",
            tracker.unmarked_files()
        );
    }
}

fn make_cli_tracker(op: &str) -> ProgressTracker {
    ProgressTracker::new(op, 0, 0, |ev| {
        eprint!(
            "\r[{:.1}%] {}/{} files · {:.2} MB/s · {}",
            ev.percent, ev.files_done, ev.files_total, ev.speed_mb_s, ev.current_file
        );
        let _ = io::stderr().flush();
    })
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}
