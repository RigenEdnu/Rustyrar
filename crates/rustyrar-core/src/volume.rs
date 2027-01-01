use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tempfile::{NamedTempFile, TempPath};

use crate::RustyRarError;
use crate::model::SkippedEntry;
use crate::progress::CancelToken;

/// Minimum allowed split volume size (4 KB) to prevent accidental millions of tiny part files.
pub const MIN_VOLUME_SIZE: u64 = 4 * 1024;

/// Classification of a resolved archive volume set on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeKind {
    /// Standard single-file archive.
    Single,
    /// Sequential byte-split volumes (`.001`, `.002`, ...), used by `.7z.001`, `.zip.001`, `.tar.gz.001`, etc.
    NumberedSplit,
    /// Native multi-part RAR archive (`.part1.rar`, `.part2.rar`, ... or legacy `.rar` + `.r00`, `.r01`, ...).
    RarMultipart,
}

/// Resolved ordered list of volume files belonging to an archive.
#[derive(Debug, Clone)]
pub struct VolumeSet {
    pub kind: VolumeKind,
    /// First volume path (e.g. `backup.7z.001` or `movie.part1.rar`).
    pub first_volume: PathBuf,
    /// Logical archive filename with the volume suffix removed (e.g. `backup.7z` or `movie.rar`),
    /// used for inner extension detection and single-stream output naming.
    pub logical_archive_path: PathBuf,
    /// Ordered list of all volume paths from first to last.
    pub volumes: Vec<PathBuf>,
    /// Combined byte size across all volumes in the set.
    pub total_size: u64,
}

impl VolumeSet {
    pub fn volume_count(&self) -> usize {
        self.volumes.len()
    }
}

/// Parse a human-readable volume size string such as `"100M"`, `"700MB"`, `"4G"`, `"1.5GB"`, `"512K"`, or `"65536"`.
pub fn parse_volume_size(raw: &str) -> Result<u64, RustyRarError> {
    let bytes = parse_size(raw)?;
    if bytes < MIN_VOLUME_SIZE {
        return Err(RustyRarError::InvalidInput(format!(
            "volume size must be at least {MIN_VOLUME_SIZE} bytes (4 KB), got {bytes} B"
        )));
    }
    Ok(bytes)
}

/// Parse a size like `parse_volume_size`, but allow any, also 0.
fn parse_size(raw: &str) -> Result<u64, RustyRarError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RustyRarError::InvalidInput("the size cannot be empty".to_owned()));
    }

    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let (num_part, unit_part) = trimmed.split_at(split_idx);
    let num: f64 = num_part
        .trim()
        .parse()
        .map_err(|_| RustyRarError::InvalidInput(format!("invalid size number: '{trimmed}'")))?;

    let multiplier: f64 = match unit_part.trim().to_ascii_lowercase().as_str() {
        "" | "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        other => {
            return Err(RustyRarError::InvalidInput(format!(
                "unknown size unit '{other}' in '{trimmed}' (use B, KB, MB, or GB)"
            )));
        }
    };

    let bytes_f = num * multiplier;
    if bytes_f > u64::MAX as f64 {
        return Err(RustyRarError::InvalidInput(format!(
            "the size is too large: '{trimmed}'"
        )));
    }
    Ok(bytes_f.round() as u64)
}

/// Format a byte count as a compact human-readable label (e.g. `"100 MB"`).
pub fn format_volume_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB && bytes % GB == 0 {
        format!("{} GB", bytes / GB)
    } else if bytes >= MB && bytes % MB == 0 {
        format!("{} MB", bytes / MB)
    } else if bytes >= KB && bytes % KB == 0 {
        format!("{} KB", bytes / KB)
    } else if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Parse trailing numbered split suffix `.<digits>` (3 to 6 digits, value >= 1),
/// returning `(base_name, digit_width, part_number)`.
pub fn split_numbered_suffix(file_name: &str) -> Option<(&str, usize, u32)> {
    let (base, digits) = file_name.rsplit_once('.')?;
    if base.is_empty() || digits.len() < 3 || digits.len() > 6 {
        return None;
    }
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num: u32 = digits.parse().ok()?;
    if num == 0 {
        return None;
    }
    Some((base, digits.len(), num))
}

/// Split off `.rar` (case-insensitive).
fn split_rar_extension(file_name: &str) -> Option<(&str, &str)> {
    // This can be inside of a character.
    let start = file_name.len().checked_sub(".rar".len())?;
    let (stem, ext) = file_name.split_at_checked(start)?;
    ext.eq_ignore_ascii_case(".rar").then_some((stem, ext))
}

/// Parse `<stem>.part<digits>.rar` (case-insensitive), returning
/// `(stem, part_literal, digit_width, part_number, rar_ext_literal)`.
pub fn split_rar_part_suffix(file_name: &str) -> Option<(&str, &str, usize, u32, &str)> {
    if file_name.len() < 11 {
        return None;
    }
    let (before_rar, rar_ext) = split_rar_extension(file_name)?;
    let dot_idx = before_rar.rfind('.')?;
    let after_dot = &before_rar[dot_idx..];
    // The fifth byte can be inside of a character.
    let (part_tag, digits) = after_dot.split_at_checked(".part".len())?;
    if !part_tag.eq_ignore_ascii_case(".part") {
        return None;
    }
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let stem = &before_rar[..dot_idx];
    if stem.is_empty() {
        return None;
    }
    let num: u32 = digits.parse().ok()?;
    if num == 0 {
        return None;
    }
    Some((stem, part_tag, digits.len(), num, rar_ext))
}

/// Parse legacy RAR continuation suffix `<stem>.r<2..=3 digits>` (e.g. `archive.r00`, `archive.r01`),
/// returning `(stem, r_char, digit_width, index_from_0)`.
pub fn split_legacy_rar_r_suffix(file_name: &str) -> Option<(&str, char, usize, u32)> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    if stem.is_empty() || (ext.len() != 3 && ext.len() != 4) {
        return None;
    }
    let mut chars = ext.chars();
    let r_ch = chars.next()?;
    if r_ch != 'r' && r_ch != 'R' {
        return None;
    }
    let digits = chars.as_str();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num: u32 = digits.parse().ok()?;
    Some((stem, r_ch, digits.len(), num))
}

/// Strip a multi-volume suffix from a filename so format detection sees the underlying archive name:
/// - `"backup.7z.001"` -> `"backup.7z"`
/// - `"bundle.tar.gz.002"` -> `"bundle.tar.gz"`
/// - `"movie.part02.rar"` -> `"movie.rar"`
/// - `"movie.r00"` -> `"movie.rar"`
pub fn strip_volume_suffix(file_name: &str) -> String {
    if let Some((base, _, _)) = split_numbered_suffix(file_name) {
        return base.to_owned();
    }
    if let Some((stem, _, _, _, rar_ext)) = split_rar_part_suffix(file_name) {
        return format!("{stem}{rar_ext}");
    }
    if let Some((stem, _, _, _)) = split_legacy_rar_r_suffix(file_name) {
        return format!("{stem}.rar");
    }
    file_name.to_owned()
}

/// Normalize an output path before creating `.001, .002, ...` split volumes so passing
/// `backup.7z.001` does not produce `backup.7z.001.001`.
pub fn strip_split_output_suffix(path: &Path) -> PathBuf {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return path.to_path_buf();
    };
    if let Some((base, _, 1)) = split_numbered_suffix(name) {
        return match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.join(base),
            _ => PathBuf::from(base),
        };
    }
    path.to_path_buf()
}

fn find_sibling_case_insensitive(dir: &Path, wanted_name: &str) -> PathBuf {
    let direct = dir.join(wanted_name);
    if direct.is_file() {
        return direct;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.eq_ignore_ascii_case(wanted_name) && entry.path().is_file() {
                    return entry.path();
                }
            }
        }
    }
    direct
}

/// Resolve any path belonging to a single-file or multi-volume archive into its full ordered `VolumeSet`.
///
/// Works even when the user opens a middle volume (e.g. `.002`, `.part3.rar`, `.r01`), and reports
/// a clear error if the first volume or any intermediate volume in the sequence is missing.
pub fn resolve_volume_set(path: &Path) -> Result<VolumeSet, RustyRarError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();

    // 1. Numbered byte-split volumes: `<base>.001`, `<base>.002`, ...
    if let Some((base, width, _clicked_num)) = split_numbered_suffix(file_name) {
        let first_name = format!("{base}.{:0width$}", 1, width = width);
        let first_volume = find_sibling_case_insensitive(parent, &first_name);
        if !first_volume.is_file() {
            if !path.exists() {
                return Err(RustyRarError::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("archive not found: {}", path.display()),
                )));
            }
            return Err(RustyRarError::InvalidInput(format!(
                "missing first volume '{}' required to open split archive",
                first_volume.display()
            )));
        }

        let mut volumes = Vec::new();
        let mut total_size = 0u64;
        let mut n = 1u32;
        loop {
            let cand_name = format!("{base}.{:0width$}", n, width = width);
            let cand = find_sibling_case_insensitive(parent, &cand_name);
            if !cand.is_file() {
                break;
            }
            total_size = total_size.saturating_add(fs::metadata(&cand)?.len());
            volumes.push(cand);
            n += 1;
        }

        // Check for a gap if a higher-numbered sibling exists in the same folder.
        let last_num = volumes.len() as u32;
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                if let Some(other_name) = entry.file_name().to_str() {
                    if let Some((other_base, _, other_num)) = split_numbered_suffix(other_name) {
                        if other_base.eq_ignore_ascii_case(base)
                            && other_num > last_num
                            && entry.path().is_file()
                        {
                            let missing = parent.join(format!(
                                "{base}.{:0width$}",
                                last_num + 1,
                                width = width
                            ));
                            return Err(RustyRarError::InvalidInput(format!(
                                "missing volume '{}' in multi-volume archive",
                                missing.display()
                            )));
                        }
                    }
                }
            }
        }

        return Ok(VolumeSet {
            kind: VolumeKind::NumberedSplit,
            first_volume,
            logical_archive_path: parent.join(base),
            volumes,
            total_size,
        });
    }

    // 2. Modern multi-part RAR: `<stem>.part1.rar`, `<stem>.part01.rar`, ...
    if let Some((stem, part_tag, width, _clicked_num, rar_ext)) = split_rar_part_suffix(file_name) {
        let first_name = format!("{stem}{part_tag}{:0width$}{rar_ext}", 1, width = width);
        let first_volume = find_sibling_case_insensitive(parent, &first_name);
        if !first_volume.is_file() {
            if !path.exists() {
                return Err(RustyRarError::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("archive not found: {}", path.display()),
                )));
            }
            return Err(RustyRarError::InvalidInput(format!(
                "missing first RAR volume '{}'",
                first_volume.display()
            )));
        }

        let mut volumes = Vec::new();
        let mut total_size = 0u64;
        let mut n = 1u32;
        loop {
            let cand_name = format!("{stem}{part_tag}{:0width$}{rar_ext}", n, width = width);
            let cand = find_sibling_case_insensitive(parent, &cand_name);
            if !cand.is_file() {
                break;
            }
            total_size = total_size.saturating_add(fs::metadata(&cand)?.len());
            volumes.push(cand);
            n += 1;
        }

        let last_num = volumes.len() as u32;
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                if let Some(other_name) = entry.file_name().to_str() {
                    if let Some((other_stem, _, _, other_num, _)) = split_rar_part_suffix(other_name)
                    {
                        if other_stem.eq_ignore_ascii_case(stem)
                            && other_num > last_num
                            && entry.path().is_file()
                        {
                            let missing = parent.join(format!(
                                "{stem}{part_tag}{:0width$}{rar_ext}",
                                last_num + 1,
                                width = width
                            ));
                            return Err(RustyRarError::InvalidInput(format!(
                                "missing RAR volume '{}' in multi-volume archive",
                                missing.display()
                            )));
                        }
                    }
                }
            }
        }

        return Ok(VolumeSet {
            kind: VolumeKind::RarMultipart,
            first_volume,
            logical_archive_path: parent.join(format!("{stem}{rar_ext}")),
            volumes,
            total_size,
        });
    }

    // 3. Legacy multi-part RAR: `<stem>.rar` + `<stem>.r00`, `<stem>.r01`, ...
    if let Some((stem, r_ch, width, _idx)) = split_legacy_rar_r_suffix(file_name) {
        let first_volume = find_sibling_case_insensitive(parent, &format!("{stem}.rar"));
        if !first_volume.is_file() {
            if !path.exists() {
                return Err(RustyRarError::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("archive not found: {}", path.display()),
                )));
            }
            return Err(RustyRarError::InvalidInput(format!(
                "missing first RAR volume '{}'",
                first_volume.display()
            )));
        }
        return collect_legacy_rar_set(parent, stem, r_ch, width, first_volume);
    }

    if let Some((stem, _)) = split_rar_extension(file_name).filter(|(stem, _)| !stem.is_empty()) {
        let r00 = find_sibling_case_insensitive(parent, &format!("{stem}.r00"));
        if path.is_file() && r00.is_file() {
            return collect_legacy_rar_set(parent, stem, 'r', 2, path.to_path_buf());
        }
    }

    // 4. Standard single-file archive.
    let meta = fs::metadata(path)?;
    Ok(VolumeSet {
        kind: VolumeKind::Single,
        first_volume: path.to_path_buf(),
        logical_archive_path: path.to_path_buf(),
        volumes: vec![path.to_path_buf()],
        total_size: meta.len(),
    })
}

fn collect_legacy_rar_set(
    parent: &Path,
    stem: &str,
    r_ch: char,
    width: usize,
    first_volume: PathBuf,
) -> Result<VolumeSet, RustyRarError> {
    let mut total_size = fs::metadata(&first_volume)?.len();
    let mut volumes = vec![first_volume.clone()];
    let mut idx = 0u32;
    loop {
        let cand_name = format!("{stem}.{r_ch}{:0width$}", idx, width = width);
        let cand = find_sibling_case_insensitive(parent, &cand_name);
        if !cand.is_file() {
            break;
        }
        total_size = total_size.saturating_add(fs::metadata(&cand)?.len());
        volumes.push(cand);
        idx += 1;
    }

    // `idx` is the next expected `.rNN` index (0 if `.r00` was missing).
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            if let Some(other_name) = entry.file_name().to_str() {
                if let Some((other_stem, _, _, other_idx)) = split_legacy_rar_r_suffix(other_name) {
                    if other_stem.eq_ignore_ascii_case(stem)
                        && other_idx >= idx
                        && entry.path().is_file()
                    {
                        let missing =
                            parent.join(format!("{stem}.{r_ch}{:0width$}", idx, width = width));
                        return Err(RustyRarError::InvalidInput(format!(
                            "missing RAR volume '{}' in multi-volume archive",
                            missing.display()
                        )));
                    }
                }
            }
        }
    }

    Ok(VolumeSet {
        kind: VolumeKind::RarMultipart,
        logical_archive_path: first_volume.clone(),
        first_volume,
        volumes,
        total_size,
    })
}

#[derive(Debug, Clone)]
struct VolumeSegment {
    path: PathBuf,
    start_offset: u64,
    len: u64,
}

/// Virtual contiguous `Read + Seek` view across one or more split volume files.
/// Keeps at most one OS file handle open at a time.
pub struct MultiVolumeReader {
    segments: Vec<VolumeSegment>,
    total_len: u64,
    pos: u64,
    open_idx: Option<usize>,
    open_file: Option<File>,
    open_file_pos: u64,
}

impl MultiVolumeReader {
    pub fn open(set: &VolumeSet) -> Result<Self, RustyRarError> {
        Self::from_paths(&set.volumes)
    }

    pub fn from_paths(paths: &[PathBuf]) -> Result<Self, RustyRarError> {
        if paths.is_empty() {
            return Err(RustyRarError::InvalidInput(
                "multi-volume reader requires at least one volume path".to_owned(),
            ));
        }
        let mut segments = Vec::with_capacity(paths.len());
        let mut offset = 0u64;
        for p in paths {
            let len = fs::metadata(p)?.len();
            segments.push(VolumeSegment {
                path: p.clone(),
                start_offset: offset,
                len,
            });
            offset = offset.saturating_add(len);
        }
        Ok(Self {
            segments,
            total_len: offset,
            pos: 0,
            open_idx: None,
            open_file: None,
            open_file_pos: 0,
        })
    }

    pub fn total_len(&self) -> u64 {
        self.total_len
    }
}

impl Read for MultiVolumeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.total_len {
            return Ok(0);
        }

        // Advance through any 0-byte volume segments if present.
        let mut seg_idx = self
            .segments
            .partition_point(|seg| seg.start_offset.saturating_add(seg.len) <= self.pos);
        while seg_idx < self.segments.len() && self.segments[seg_idx].len == 0 {
            seg_idx += 1;
        }
        if seg_idx >= self.segments.len() {
            return Ok(0);
        }

        let seg_start = self.segments[seg_idx].start_offset;
        let seg_len = self.segments[seg_idx].len;
        let local_pos = self.pos - seg_start;
        let rem = seg_len - local_pos;

        if self.open_idx != Some(seg_idx) {
            let mut f = File::open(&self.segments[seg_idx].path)?;
            if local_pos > 0 {
                f.seek(SeekFrom::Start(local_pos))?;
            }
            self.open_file = Some(f);
            self.open_idx = Some(seg_idx);
            self.open_file_pos = local_pos;
        } else if self.open_file_pos != local_pos {
            if let Some(f) = self.open_file.as_mut() {
                f.seek(SeekFrom::Start(local_pos))?;
                self.open_file_pos = local_pos;
            }
        }

        let max_read = (buf.len() as u64).min(rem) as usize;
        let file = self.open_file.as_mut().expect("open segment file");
        let n = file.read(&mut buf[..max_read])?;
        self.pos += n as u64;
        self.open_file_pos += n as u64;
        Ok(n)
    }
}

impl Seek for MultiVolumeReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i128 = match style {
            SeekFrom::Start(off) => off as i128,
            SeekFrom::End(delta) => self.total_len as i128 + delta as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of multi-volume stream",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

/// Seekable multi-volume writer that splits a byte stream into fixed-size `.001`, `.002`, ... files.
///
/// Supports backward seeking (required by `SevenZWriter` signature headers and `ZipWriter` headers)
/// and automatically removes partial volume files on `Drop` if an operation fails or is cancelled
/// before `commit()` is called.
pub struct MultiVolumeWriter {
    base_path: PathBuf,
    volume_size: u64,
    /// The names that the volumes will get.
    parts: Vec<PathBuf>,
    /// Where they are written. `commit()` renames them.
    temps: Vec<TempPath>,
    overwrite: bool,
    pos: u64,
    total_len: u64,
    open_idx: Option<usize>,
    open_file: Option<File>,
    open_file_pos: u64,
}

impl MultiVolumeWriter {
    /// Replaces an older archive.
    pub fn new(output_path: &Path, volume_size: u64) -> Result<Self, RustyRarError> {
        Self::create(output_path, volume_size, true)
    }

    fn create(
        output_path: &Path,
        volume_size: u64,
        overwrite: bool,
    ) -> Result<Self, RustyRarError> {
        if volume_size < MIN_VOLUME_SIZE {
            return Err(RustyRarError::InvalidInput(format!(
                "volume size must be at least {MIN_VOLUME_SIZE} bytes (4 KB), got {volume_size} B"
            )));
        }
        let base_path = strip_split_output_suffix(output_path);
        if let Some(parent) = base_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }

        let mut writer = Self {
            base_path,
            volume_size,
            parts: Vec::new(),
            temps: Vec::new(),
            overwrite,
            pos: 0,
            total_len: 0,
            open_idx: None,
            open_file: None,
            open_file_pos: 0,
        };
        writer.ensure_part(0)?;
        Ok(writer)
    }

    fn format_part_path(base_path: &Path, part_number_1_based: u32) -> PathBuf {
        let mut os = base_path.as_os_str().to_os_string();
        os.push(format!(".{part_number_1_based:03}"));
        PathBuf::from(os)
    }

    fn ensure_part(&mut self, vol_idx: usize) -> io::Result<()> {
        while self.parts.len() <= vol_idx {
            let part_num = (self.parts.len() + 1) as u32;
            let part_path = Self::format_part_path(&self.base_path, part_num);
            self.temps.push(new_temp(folder_of(&part_path))?.into_temp_path());
            self.parts.push(part_path);
        }
        Ok(())
    }

    fn open_part_at(&mut self, vol_idx: usize, offset_in_vol: u64) -> io::Result<&mut File> {
        self.ensure_part(vol_idx)?;
        if self.open_idx != Some(vol_idx) {
            if let Some(mut prev) = self.open_file.take() {
                prev.flush()?;
            }
            let mut f = OpenOptions::new().read(true).write(true).open(&self.temps[vol_idx])?;
            if offset_in_vol > 0 {
                f.seek(SeekFrom::Start(offset_in_vol))?;
            }
            self.open_file = Some(f);
            self.open_idx = Some(vol_idx);
            self.open_file_pos = offset_in_vol;
        } else if self.open_file_pos != offset_in_vol {
            if let Some(f) = self.open_file.as_mut() {
                f.seek(SeekFrom::Start(offset_in_vol))?;
                self.open_file_pos = offset_in_vol;
            }
        }
        Ok(self.open_file.as_mut().expect("open part handle"))
    }

    fn write_raw_at_cursor(&mut self, buf: &[u8]) -> io::Result<usize> {
        let vol_idx = (self.pos / self.volume_size) as usize;
        let offset_in_vol = self.pos % self.volume_size;
        let space_in_vol = self.volume_size - offset_in_vol;
        let to_write = (buf.len() as u64).min(space_in_vol) as usize;

        let file = self.open_part_at(vol_idx, offset_in_vol)?;
        let n = file.write(&buf[..to_write])?;
        self.pos += n as u64;
        self.open_file_pos += n as u64;
        if self.pos > self.total_len {
            self.total_len = self.pos;
        }
        Ok(n)
    }

    /// Give the volumes their names, and return these.
    pub fn commit(self) -> Result<Vec<PathBuf>, RustyRarError> {
        self.commit_unless(&CancelToken::new(), &mut Vec::new())
    }

    fn commit_unless(
        mut self,
        cancel: &CancelToken,
        skipped: &mut Vec<SkippedEntry>,
    ) -> Result<Vec<PathBuf>, RustyRarError> {
        if let Some(mut f) = self.open_file.take() {
            f.flush()?;
        }
        self.open_idx = None;
        for temp in &self.temps {
            cancel.check()?;
            OpenOptions::new().write(true).open(temp)?.sync_all()?;
        }
        cancel.check()?;
        skipped.extend(self.put_in_place()?);
        Ok(std::mem::take(&mut self.parts))
    }

    /// Give all volumes their names, or none, and then the older set is as it was.
    ///
    /// The old volumes are first moved aside, beginning with the first, and the first of the new
    /// ones comes last. So at every moment there is one of the sets, or one that has no first
    /// volume and cannot be opened, but no mix of both.
    ///
    /// Returns a note if old volumes could not be removed.
    fn put_in_place(&mut self) -> Result<Option<SkippedEntry>, RustyRarError> {
        let aside = if self.overwrite {
            move_aside(replaceable_volumes(&self.base_path)?)?
        } else {
            check_free(&self.base_path, true)?;
            Vec::new()
        };
        let temps = std::mem::take(&mut self.temps);
        let mut placed: Vec<(&Path, Identity)> = Vec::new();
        for (temp, path) in temps.into_iter().zip(&self.parts).rev() {
            match place(temp, path) {
                Ok(identity) => placed.push((path, identity)),
                Err(e) => {
                    let mut problems = take_back(placed);
                    problems.extend(move_back(aside));
                    return Err(with_problems(e, &problems));
                }
            }
        }
        Ok(remove_old(aside, &self.parts[0]))
    }
}

/// Remove old volumes that were moved aside. The new archive is complete, so a failure is only a
/// note about `archive`.
fn remove_old(aside: Vec<(PathBuf, PathBuf)>, archive: &Path) -> Option<SkippedEntry> {
    let mut left = Vec::new();
    for (_, hidden) in aside {
        match fs::remove_file(&hidden) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                left.push(format!("'{}' ({e})", hidden.display()));
            }
            _ => {}
        }
    }
    (!left.is_empty()).then(|| SkippedEntry {
        path: archive.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        reason: format!("volumes of the old archive could not be removed: {}", left.join(", ")),
    })
}

/// The device and the number on it.
#[cfg(unix)]
type FileId = (u64, u64);
/// The date when it was made.
#[cfg(not(unix))]
type FileId = Option<SystemTime>;

/// Tells whether a file is still the same one, and was not written to.
#[derive(Debug, PartialEq, Eq)]
struct Identity {
    file: FileId,
    len: u64,
    modified: Option<SystemTime>,
}

impl Identity {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            #[cfg(unix)]
            file: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
            #[cfg(not(unix))]
            file: meta.created().ok(),
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

/// Rename a finished volume to its name, which must be free.
fn place(temp: TempPath, path: &Path) -> Result<Identity, RustyRarError> {
    // The open file stays ours, whatever happens to the name. Some disks give a file another
    // number when it is renamed, so look at it after that.
    let file = File::open(&temp)?;
    let before = Identity::of(&file.metadata()?);
    persist_new(temp, path)?;
    Ok(file.metadata().map_or(before, |meta| Identity::of(&meta)))
}

/// Remove volumes that were placed, unless another program has replaced or changed them. Returns
/// what the user has to know.
fn take_back(placed: Vec<(&Path, Identity)>) -> Vec<String> {
    let mut problems = Vec::new();
    for (path, identity) in placed {
        let result = match fs::symlink_metadata(path) {
            Ok(meta) if Identity::of(&meta) == identity => fs::remove_file(path),
            Ok(_) => {
                problems.push(format!("'{}' was changed meanwhile and stays", path.display()));
                continue;
            }
            Err(e) => Err(e),
        };
        match result {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                problems.push(format!("'{}' could not be removed: {e}", path.display()));
            }
            _ => {}
        }
    }
    problems
}

/// The volumes of an older set, up to the first number that is missing.
fn old_volumes(base_path: &Path) -> Result<Vec<PathBuf>, RustyRarError> {
    let mut found = Vec::new();
    for number in 1.. {
        let path = MultiVolumeWriter::format_part_path(base_path, number);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                return Err(RustyRarError::InvalidInput(format!(
                    "output path is not a file: {}",
                    path.display()
                )));
            }
            Ok(_) => found.push(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(found)
}

/// The volumes that a new set replaces. An error if something else has the name of a volume, such as
/// after a gap. It can be anything, so it is not replaced, but it would be in the way, or look like a
/// part of the new archive.
fn replaceable_volumes(base_path: &Path) -> Result<Vec<PathBuf>, RustyRarError> {
    let old = old_volumes(base_path)?;
    let file = |path: &Path| fs::symlink_metadata(path).ok().map(|meta| Identity::of(&meta).file);
    for (path, number) in volumes_named_like(base_path)? {
        // The case of the name can differ, and then the disk decides whether it is the same file.
        let is_old = old.get(number as usize - 1).is_some_and(|old| {
            old.extension() == path.extension() && (*old == path || file(old) == file(&path))
        });
        // Reading an archive ignores folders, but a volume cannot replace one. It also ignores a
        // first volume that is named in another way.
        let name = MultiVolumeWriter::format_part_path(base_path, number);
        let is_in_the_way = path.is_file() || path.extension() == name.extension();
        if !is_old && number > 1 && is_in_the_way {
            return Err(RustyRarError::InvalidInput(format!(
                "'{}' would look like a volume of the new archive. Move it to another folder first",
                path.display()
            )));
        }
    }
    Ok(old)
}

/// Fail before the work if a new split archive cannot replace what is there.
pub(crate) fn check_replaceable(output_path: &Path) -> Result<(), RustyRarError> {
    replaceable_volumes(&strip_split_output_suffix(output_path)).map(drop)
}

/// Everything in the folder that has the name of a volume of `base_path`, with its number.
fn volumes_named_like(base_path: &Path) -> Result<Vec<(PathBuf, u32)>, RustyRarError> {
    let name = base_path.file_name().unwrap_or_default().to_string_lossy();
    let entries = match fs::read_dir(folder_of(base_path)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        let other = entry?.file_name();
        let other = other.to_string_lossy();
        let Some((stem, _, number)) = split_numbered_suffix(&other) else {
            continue;
        };
        // Reading an archive ignores the case, also where the disk does not.
        if stem.eq_ignore_ascii_case(&name) {
            found.push((base_path.with_file_name(&*other), number));
            continue;
        }
        // The disk knows best which names are the same, such as with `Ä` and `ä`.
        let suffix = &other[stem.len()..];
        if seen.insert(suffix.to_owned()) {
            let mut path = base_path.as_os_str().to_owned();
            path.push(suffix);
            if is_there(path.as_ref())? {
                found.push((path.into(), number));
            }
        }
    }
    Ok(found)
}

fn is_there(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The older archive that a new one at `output_path` replaces: one file, or its volumes.
pub(crate) fn old_archive(
    output_path: &Path,
    split: bool,
) -> Result<Vec<PathBuf>, RustyRarError> {
    if split {
        return old_volumes(&strip_split_output_suffix(output_path));
    }
    Ok(vec![output_path.to_owned()])
}

/// Give old volumes, in order, hidden names beside them. Returns both names of each. They are not
/// removed on their own, so after a crash they are still there.
fn move_aside(old: Vec<PathBuf>) -> Result<Vec<(PathBuf, PathBuf)>, RustyRarError> {
    let mut moved = Vec::new();
    for path in old {
        // The number shows which volume it is.
        let number = path.extension().unwrap_or_default().to_string_lossy();
        let hidden = tempfile::Builder::new()
            .prefix(&format!("{TEMP_PREFIX}old.{number}."))
            .make_in(folder_of(&path), |hidden| fs::rename(&path, hidden))
            .map(|mut moved| {
                moved.disable_cleanup(true);
                moved.path().to_owned()
            });
        match hidden {
            Ok(hidden) => moved.push((path, hidden)),
            Err(e) => return Err(with_problems(e.into(), &move_back(moved))),
        }
    }
    Ok(moved)
}

/// Undo `move_aside`, the first volume last. Returns what the user has to know.
fn move_back(moved: Vec<(PathBuf, PathBuf)>) -> Vec<String> {
    let mut problems = Vec::new();
    for (path, hidden) in moved.into_iter().rev() {
        let result = TempPath::try_from_path(&hidden).map_err(Into::into).and_then(|mut temp| {
            // It must not be removed if the name is taken.
            temp.disable_cleanup(true);
            persist_new(temp, &path)
        });
        if let Err(e) = result {
            let (path, hidden) = (path.display(), hidden.display());
            problems.push(format!("the old '{path}' is now '{hidden}': {e}"));
        }
    }
    problems
}

fn with_problems(error: RustyRarError, problems: &[String]) -> RustyRarError {
    if problems.is_empty() {
        return error;
    }
    let text = problems.join("; ");
    match error {
        RustyRarError::AlreadyExists(path) => {
            RustyRarError::AlreadyExists(format!("{path} ({text})"))
        }
        RustyRarError::Io(e) => io::Error::new(e.kind(), format!("{e} ({text})")).into(),
        error => error,
    }
}

impl Write for MultiVolumeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        // If a caller sought past `total_len` (for example `SevenZWriter::new` seeking to byte 32
        // before writing compressed data), zero-fill the gap so earlier segments have exact sizes.
        if self.pos > self.total_len {
            let target_pos = self.pos;
            self.pos = self.total_len;
            let zeros = [0u8; 4096];
            while self.pos < target_pos {
                let rem = (target_pos - self.pos).min(zeros.len() as u64) as usize;
                let n = self.write_raw_at_cursor(&zeros[..rem])?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to zero-fill multi-volume gap",
                    ));
                }
            }
        }

        self.write_raw_at_cursor(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = self.open_file.as_mut() {
            f.flush()?;
        }
        Ok(())
    }
}

impl Seek for MultiVolumeWriter {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i128 = match style {
            SeekFrom::Start(off) => off as i128,
            SeekFrom::End(delta) => self.total_len as i128 + delta as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of multi-volume writer",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

impl Drop for MultiVolumeWriter {
    fn drop(&mut self) {
        // The temporary files remove themselves after this, and some systems want them closed.
        let _ = self.open_file.take();
    }
}

/// Unified buffered output sink supporting both single-file and multi-volume archive creation.
pub enum ArchiveSink {
    /// Written to a temporary file next to the target, which `commit` renames into place.
    Single {
        path: PathBuf,
        target: PathBuf,
        overwrite: bool,
        writer: BufWriter<NamedTempFile>,
    },
    Split {
        writer: BufWriter<MultiVolumeWriter>,
    },
}

impl ArchiveSink {
    /// Without `overwrite`, a name that is taken stays as it is, also if that happens only before
    /// `commit`, which then gives `AlreadyExists`.
    pub fn create(
        output_path: &Path,
        volume_size: Option<u64>,
        overwrite: bool,
    ) -> Result<Self, RustyRarError> {
        match volume_size {
            Some(vol_bytes) => {
                let mv = MultiVolumeWriter::create(output_path, vol_bytes, overwrite)?;
                Ok(Self::Split {
                    writer: BufWriter::with_capacity(1024 * 1024, mv),
                })
            }
            None => {
                let (target, file) = if overwrite {
                    create_temp_beside(output_path)?
                } else {
                    let folder = folder_of(output_path);
                    fs::create_dir_all(folder)?;
                    (output_path.to_path_buf(), new_temp(folder)?)
                };
                Ok(Self::Single {
                    path: output_path.to_path_buf(),
                    target,
                    overwrite,
                    writer: BufWriter::with_capacity(1024 * 1024, file),
                })
            }
        }
    }

    /// Flush buffers, commit volume files, and return `(primary_output_path, volume_count)`.
    ///
    /// This replaces an older archive, so it is the last chance to pause or cancel. What is left of
    /// that archive is added to `skipped`.
    pub fn commit(
        self,
        cancel: &CancelToken,
        skipped: &mut Vec<SkippedEntry>,
    ) -> Result<(PathBuf, usize), RustyRarError> {
        match self {
            Self::Single {
                path,
                target,
                overwrite,
                writer,
            } => {
                let file = writer
                    .into_inner()
                    .map_err(|e| RustyRarError::Io(e.into_error()))?;
                file.as_file().sync_all()?;
                cancel.check()?;
                if overwrite {
                    file.persist(target).map_err(|e| e.error)?;
                } else {
                    persist_new(file.into_temp_path(), &target)?;
                }
                Ok((path, 1))
            }
            Self::Split { writer } => {
                let mv = writer
                    .into_inner()
                    .map_err(|e| RustyRarError::Io(e.into_error()))?;
                let parts = mv.commit_unless(cancel, skipped)?;
                let first = parts
                    .first()
                    .cloned()
                    .ok_or_else(|| RustyRarError::Other("no split volume created".to_owned()))?;
                Ok((first, parts.len()))
            }
        }
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

fn already_exists(path: &Path) -> RustyRarError {
    RustyRarError::AlreadyExists(path.display().to_string())
}

/// `AlreadyExists` if something has the name of the new archive. If it will be split, also if there
/// is any volume of an older one: a later volume would look like a part of the new archive.
pub(crate) fn check_free(output_path: &Path, split: bool) -> Result<(), RustyRarError> {
    let base = if split { strip_split_output_suffix(output_path) } else { output_path.to_owned() };
    if split && let Some((path, _)) = volumes_named_like(&base)?.first() {
        return Err(already_exists(path));
    }
    let first = if split { MultiVolumeWriter::format_part_path(&base, 1) } else { base };
    if is_there(&first)? { Err(already_exists(&first)) } else { Ok(()) }
}

/// Rename a file to a name that must be free, or remove it and give `AlreadyExists`.
fn persist_new(temp: TempPath, path: &Path) -> Result<(), RustyRarError> {
    let temp = match temp.persist_noclobber(path) {
        Ok(()) => return Ok(()),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(already_exists(path));
        }
        Err(e) => e.path,
    };
    match reserve_and_persist(temp, path).map_err(|e| e.error)? {
        None => Ok(()),
        Some(_) => Err(already_exists(path)),
    }
}

/// An empty file that holds a name until the new file replaces it.
pub(crate) struct Reserved {
    pub(crate) path: PathBuf,
    file: FileId,
}

impl Reserved {
    /// Take a name for a test.
    #[cfg(test)]
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Ok(Self { path: path.to_owned(), file: Identity::of(&file.metadata()?).file })
    }

    /// Remove it, if it is certainly this one and still empty. It is an error if it may be left. With
    /// content it is a file of somebody else, and stays.
    pub(crate) fn remove(&self) -> Result<(), RustyRarError> {
        if !is_there(&self.path)? {
            return Ok(());
        }
        match check_placeholder(&self.path, &self.file) {
            Err(RustyRarError::AlreadyExists(_)) => Ok(()),
            Err(e) => Err(e),
            Ok(()) => Ok(fs::remove_file(&self.path)?),
        }
    }
}

/// Why a file did not get its name.
pub(crate) struct NotPlaced {
    pub(crate) error: RustyRarError,
    /// It may still be there.
    #[allow(dead_code)]
    pub(crate) reserved: Option<Reserved>,
}

impl From<RustyRarError> for NotPlaced {
    fn from(error: RustyRarError) -> Self {
        Self { error, reserved: None }
    }
}

/// For disks that cannot rename without replacing, such as exFAT, FAT32 and many on a network. An
/// empty file takes the name first, which only works on a free one, and then that is replaced.
///
/// This is not as safe as one step: a program that writes into the empty file, or replaces it,
/// between the last look at it and the rename loses its data. Returns the file if the name is taken.
pub(crate) fn reserve_and_persist(
    temp: TempPath,
    path: &Path,
) -> Result<Option<TempPath>, NotPlaced> {
    let file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Some(temp)),
        Err(e) => return Err(RustyRarError::from(e).into()),
    };
    let meta = file.metadata().map_err(|e| unsure(path, e))?;
    let reserved = Reserved { path: path.to_owned(), file: Identity::of(&meta).file };
    match check_placeholder(path, &reserved.file) {
        Err(RustyRarError::AlreadyExists(_)) => return Ok(Some(temp)),
        Err(error) => return Err(NotPlaced { error, reserved: Some(reserved) }),
        Ok(()) => {}
    }
    // Windows does not replace an open file.
    drop(file);
    temp.persist(path).map_err(|e| NotPlaced {
        error: e.error.into(),
        reserved: reserved.remove().is_err().then_some(reserved),
    })?;
    Ok(None)
}

/// Whether the empty file at `path` is still ours. The name only counts as taken if there is clearly
/// something else, as the caller may then do all the work again for another name.
fn check_placeholder(path: &Path, ours: &FileId) -> Result<(), RustyRarError> {
    let meta = fs::symlink_metadata(path).map_err(|e| unsure(path, e))?;
    if !meta.is_file() || meta.len() > 0 {
        return Err(already_exists(path));
    }
    if Identity::of(&meta).file != *ours {
        return Err(unsure(path, io::Error::other("it may be a file of another program")));
    }
    Ok(())
}

/// Name the file that cannot be written to. The reason stays that of the system: on a Mac, it is the
/// same for a file that is read-only and for one that the app may not touch.
fn not_writable(path: &Path, e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            io::Error::new(e.kind(), format!("cannot write to '{}': {e}", path.display()))
        }
        _ => e,
    }
}

fn unsure(path: &Path, e: io::Error) -> RustyRarError {
    let text = format!("cannot replace the empty file '{}', which may be left: {e}", path.display());
    io::Error::new(e.kind(), text).into()
}

/// A temporary file in `dir`, with the normal mode of a new file. They are private by default.
fn new_temp(dir: &Path) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(TEMP_PREFIX).suffix(TEMP_SUFFIX);
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(dir)
}

const TEMP_PREFIX: &str = ".rustyrar-";
const TEMP_SUFFIX: &str = ".tmp";

/// Create a temporary file in the folder of `output_path`. It is deleted on drop, so a failed or
/// cancelled operation leaves an existing archive as it was. Returns the path to rename it to.
fn create_temp_beside(output_path: &Path) -> Result<(PathBuf, NamedTempFile), RustyRarError> {
    let existing = match fs::metadata(output_path) {
        Ok(meta) if !meta.is_file() => {
            return Err(RustyRarError::InvalidInput(format!(
                "output path is not a file: {}",
                output_path.display()
            )));
        }
        Ok(meta) => {
            // Fail now, not after all the work, when the old archive is not writable.
            OpenOptions::new().write(true).open(output_path).map_err(|e| not_writable(output_path, e))?;
            Some(meta)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // A rename replaces a symlink itself, so follow it to the real file first.
    let target = if existing.is_some() {
        fs::canonicalize(output_path)?
    } else {
        // The file does not exist yet, but the path can still be a symlink to it.
        let mut path = output_path.to_path_buf();
        while let Ok(link) = fs::read_link(&path) {
            path = path.parent().unwrap_or_else(|| Path::new("")).join(link);
        }
        path
    };
    let dir = folder_of(&target);
    fs::create_dir_all(dir)?;
    let Some(meta) = existing else {
        let file = new_temp(dir)?;
        return Ok((target, file));
    };
    // A replacement stays private until it gets the mode of the old archive.
    let file =
        tempfile::Builder::new().prefix(TEMP_PREFIX).suffix(TEMP_SUFFIX).tempfile_in(dir)?;
    #[cfg(unix)]
    file.as_file().set_permissions(meta.permissions())?;
    #[cfg(not(unix))]
    let _ = meta;
    Ok((target, file))
}

impl Write for ArchiveSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Single { writer, .. } => writer.write(buf),
            Self::Split { writer } => writer.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Single { writer, .. } => writer.flush(),
            Self::Split { writer } => writer.flush(),
        }
    }
}

impl Seek for ArchiveSink {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Single { writer, .. } => writer.seek(pos),
            Self::Split { writer } => writer.seek(pos),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_human_volume_sizes() {
        assert_eq!(parse_volume_size("4096").unwrap(), 4096);
        assert_eq!(parse_volume_size("64K").unwrap(), 64 * 1024);
        assert_eq!(parse_volume_size("10 MB").unwrap(), 10 * 1024 * 1024);
        assert_eq!(parse_volume_size("1.5G").unwrap(), 1_610_612_736);
        assert!(parse_volume_size("0").is_err());
        assert!(parse_volume_size("100B").is_err());
        assert!(parse_volume_size("abc").is_err());
        assert_eq!(parse_size("0").unwrap(), 0);
        assert_eq!(parse_size("100B").unwrap(), 100);
    }

    #[test]
    fn strips_volume_suffixes_accurately() {
        assert_eq!(strip_volume_suffix("backup.7z.001"), "backup.7z");
        assert_eq!(strip_volume_suffix("bundle.tar.gz.012"), "bundle.tar.gz");
        assert_eq!(strip_volume_suffix("movie.part1.rar"), "movie.rar");
        assert_eq!(strip_volume_suffix("movie.PART03.RAR"), "movie.RAR");
        assert_eq!(strip_volume_suffix("legacy.r00"), "legacy.rar");
        assert_eq!(strip_volume_suffix("normal.zip"), "normal.zip");
    }

    #[test]
    fn multi_volume_writer_and_reader_roundtrip_with_back_seek() {
        let dir = TempDir::new().unwrap();
        let base = dir.path().join("test.bin");
        let payload: Vec<u8> = (0..(25 * 1024)).map(|i| (i % 251) as u8).collect();

        let mut writer = MultiVolumeWriter::new(&base, 8 * 1024).unwrap();
        // Leave a 32-byte header hole at offset 0 (simulating 7z signature header).
        writer.seek(SeekFrom::Start(32)).unwrap();
        writer.write_all(&payload).unwrap();
        // Seek back to offset 0 across volume boundaries to patch header.
        writer.seek(SeekFrom::Start(0)).unwrap();
        writer.write_all(&[0xAA; 32]).unwrap();
        let parts = writer.commit().unwrap();
        assert_eq!(parts.len(), 4);
        assert!(parts[0].ends_with("test.bin.001"));
        assert!(parts[3].ends_with("test.bin.004"));

        // Opening via volume .003 resolves the full 4-volume set starting at .001.
        let resolved = resolve_volume_set(&parts[2]).unwrap();
        assert_eq!(resolved.kind, VolumeKind::NumberedSplit);
        assert_eq!(resolved.volume_count(), 4);
        assert_eq!(resolved.total_size, 32 + payload.len() as u64);

        let mut reader = MultiVolumeReader::open(&resolved).unwrap();
        let mut all = Vec::new();
        reader.read_to_end(&mut all).unwrap();
        assert_eq!(&all[..32], &[0xAA; 32]);
        assert_eq!(&all[32..], &payload[..]);

        // Verify random backward seek across volumes.
        reader.seek(SeekFrom::End(-100)).unwrap();
        let mut tail = [0u8; 100];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail[..], &payload[payload.len() - 100..]);
    }

    /// As on disks that cannot rename without replacing.
    #[test]
    fn a_reserved_name_is_replaced_only_by_the_new_file() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("a.zip");
        let temp = || {
            let mut file = new_temp(dir.path()).unwrap();
            file.write_all(b"new").unwrap();
            file.into_temp_path()
        };
        let persist = |temp| reserve_and_persist(temp, &target).map_err(|e| {
            assert!(e.reserved.is_none());
            e.error
        });
        assert!(persist(temp()).unwrap().is_none());
        assert_eq!(fs::read(&target).unwrap(), b"new");

        fs::write(&target, "old").unwrap();
        let back = persist(temp()).unwrap().unwrap();
        assert_eq!((fs::read(&target).unwrap(), fs::read(&back).unwrap()), (b"old".into(), b"new".into()));
        drop(back);

        // The name is free again if the rename fails.
        fs::remove_file(&target).unwrap();
        let lost = temp();
        fs::remove_file(&lost).unwrap();
        let result = persist(lost);
        assert!(matches!(result, Err(RustyRarError::Io(_))), "{result:?}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_reserved_name_is_given_up_only_if_it_is_certainly_ours() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a.zip");
        let reserve = || Reserved::new(&path).unwrap();
        let ours = reserve();
        ours.remove().unwrap();
        assert!(!path.exists());
        ours.remove().unwrap();

        // It has content, so somebody else uses the name now.
        let ours = reserve();
        fs::write(&path, "theirs").unwrap();
        ours.remove().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"theirs");

        // Another empty file. The first one is still there, so they are not the same.
        fs::remove_file(&path).unwrap();
        let ours = reserve();
        fs::rename(&path, dir.path().join("other")).unwrap();
        fs::write(&path, "").unwrap();
        if cfg!(unix) {
            assert!(ours.remove().is_err() && path.exists());
        }
    }

    /// Whoever sees `AlreadyExists` may try again with another name.
    #[test]
    fn only_a_file_of_another_program_means_that_the_name_is_taken() {
        let dir = TempDir::new().unwrap();
        // On Windows, only the time of creation tells the folder and the file apart.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let path = dir.path().join("a.zip");
        fs::write(&path, "").unwrap();
        let ours = Identity::of(&fs::symlink_metadata(&path).unwrap()).file;
        check_placeholder(&path, &ours).unwrap();
        // An empty file that is not known to be ours.
        let other = Identity::of(&fs::symlink_metadata(dir.path()).unwrap()).file;
        let unsure = check_placeholder(&path, &other);
        fs::write(&path, "theirs").unwrap();
        let taken = check_placeholder(&path, &ours);
        fs::remove_file(&path).unwrap();
        let gone = check_placeholder(&path, &ours);
        fs::create_dir(&path).unwrap();
        let folder = check_placeholder(&path, &ours);
        for result in [taken, folder] {
            assert!(matches!(result, Err(RustyRarError::AlreadyExists(_))), "{result:?}");
        }
        for result in [unsure, gone] {
            assert!(
                matches!(&result, Err(RustyRarError::Io(e)) if e.to_string().contains("a.zip")),
                "{result:?}"
            );
        }
    }

    #[test]
    fn old_volumes_that_cannot_be_removed_are_named() {
        let dir = TempDir::new().unwrap();
        let path = |name: &str| dir.path().join(name);
        for name in ["hidden 1", "hidden 3"] {
            fs::write(path(name), "old").unwrap();
        }
        // Not a file, so it cannot be removed like one.
        fs::create_dir(path("hidden 2")).unwrap();
        let aside = [1, 2, 3, 4].map(|i| (path("a"), path(&format!("hidden {i}"))));
        let note = remove_old(aside.to_vec(), &path("a.001")).unwrap();
        assert_eq!(note.path, "a.001");
        assert!(note.reason.contains("hidden 2'"), "{note:?}");
        assert_eq!(note.reason.matches("hidden").count(), 1, "{note:?}");
        assert_eq!(names_in(dir.path()), ["hidden 2"]);
        fs::remove_dir(path("hidden 2")).unwrap();
        assert!(remove_old(aside.to_vec(), &path("a.001")).is_none());
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let name = |e: io::Result<fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
        let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(name).collect();
        names.sort();
        names
    }

    #[test]
    fn a_volume_that_cannot_be_placed_takes_the_others_back() {
        for old in [0, 2, 5] {
            let dir = TempDir::new().unwrap();
            let path = |i| dir.path().join(format!("a.{i:03}"));
            for i in 1..=old {
                fs::write(path(i), format!("old {i}")).unwrap();
            }
            let before = names_in(dir.path());
            let base = dir.path().join("a");
            let mut writer = MultiVolumeWriter::create(&base, 4096, old > 0).unwrap();
            writer.write_all(&[1; 3 * 4096]).unwrap();
            // The first volume comes last, so the others are placed by then.
            writer.parts[0] = dir.path().join("no-folder/a.001");
            writer.commit().unwrap_err();
            assert_eq!(names_in(dir.path()), before);
            for i in 1..=old {
                assert_eq!(fs::read_to_string(path(i)).unwrap(), format!("old {i}"));
            }
        }
    }

    #[test]
    fn only_our_own_volumes_are_taken_back() {
        let dir = TempDir::new().unwrap();
        let paths = ["a.001", "a.002", "a.003", "a.004"].map(|name| dir.path().join(name));
        let placed = paths.iter().map(|path| {
            let mut file = new_temp(dir.path()).unwrap();
            file.write_all(b"ours").unwrap();
            (path.as_path(), place(file.into_temp_path(), path).unwrap())
        });
        let placed: Vec<_> = placed.collect();
        // Another program saves its file over one, writes into the second, and removes the third.
        let theirs = dir.path().join("theirs");
        fs::write(&theirs, "them").unwrap();
        fs::rename(&theirs, &paths[0]).unwrap();
        OpenOptions::new().append(true).open(&paths[1]).unwrap().write_all(b" and more").unwrap();
        fs::remove_file(&paths[2]).unwrap();

        let problems = take_back(placed);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("a.001") && problems[1].contains("a.002"), "{problems:?}");
        assert_eq!(names_in(dir.path()), ["a.001", "a.002"]);
        assert_eq!(fs::read(&paths[0]).unwrap(), b"them");
        let error = with_problems(already_exists(&paths[3]), &problems);
        assert!(error.to_string().contains("a.001' was changed"), "{error}");
    }

    /// If the name of an old volume is taken when it should come back, it keeps the hidden one.
    #[test]
    fn an_old_volume_is_never_lost() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a.001");
        fs::write(&path, "old").unwrap();
        let moved = move_aside(vec![path.clone()]).unwrap();
        let hidden = moved[0].1.clone();
        fs::write(&path, "new").unwrap();
        let problems = move_back(moved);
        assert!(problems[0].contains(hidden.to_str().unwrap()), "{problems:?}");
        assert_eq!(fs::read(&hidden).unwrap(), b"old");
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(hidden.file_name().unwrap().to_str().unwrap().starts_with(".rustyrar-old.001."));
    }

    #[test]
    fn detects_missing_intermediate_volume() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("split.zip.001"), b"part1").unwrap();
        fs::write(dir.path().join("split.zip.003"), b"part3").unwrap();
        let err = resolve_volume_set(&dir.path().join("split.zip.001")).unwrap_err();
        assert!(err.to_string().contains("split.zip.002"));
    }

    #[test]
    fn uncommitted_writer_cleans_up_parts_on_drop() {
        let dir = TempDir::new().unwrap();
        let base = dir.path().join("aborted.zip");
        {
            let mut writer = MultiVolumeWriter::new(&base, 4096).unwrap();
            writer.write_all(&vec![1u8; 10_000]).unwrap();
            // The names are given at the end.
            assert_eq!(names_in(dir.path()).len(), 3);
            assert!(!base.with_file_name("aborted.zip.001").exists());
            // Dropped without commit()
        }
        assert!(names_in(dir.path()).is_empty());
    }
}
