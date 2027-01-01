use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use tar::Builder;
use zstd::zstd_safe::{self, CCtx, CParameter, InBuffer, OutBuffer, SafeResult};

use crate::formats::{
    InputFile, Inputs, build_listing_from_volumes, collect_input_items, make_entry,
    tar_fmt::write_tar_items,
};
use crate::model::{
    ArchiveFormat, ArchiveListing, CompressionLevel, OperationSummary, PreviewContent, TestSummary,
};
use crate::preview::{build_preview, max_preview_bytes_for_entry};
use crate::progress::{CancelToken, ProgressTracker, TrackedReader, TrackedWriter};
use crate::security::sanitize_extract_path;
use crate::volume::{ArchiveSink, MultiVolumeReader, resolve_volume_set};
use crate::zone_mark::ZoneMark;
use crate::{RustyRarError, THREAD_NAME};

pub fn list_zst(path: &Path) -> Result<ArchiveListing, RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    let archive_size = vol_set.total_size;
    let inner_name = zst_inner_name(&vol_set.logical_archive_path);
    let entry = make_entry(
        &inner_name,
        false,
        archive_size,
        Some(archive_size),
        None,
        false,
        Some("Zstandard".to_owned()),
        None,
    )?;
    build_listing_from_volumes(&vol_set, ArchiveFormat::Zst, vec![entry])
}

/// Compresses what is written to it.
///
/// The library takes in the input much faster than it can compress it, which its own threads do.
/// So most of the time can pass in `finish`, and it must be possible to cancel that. The encoder of
/// the `zstd` crate has no way to do so, and does not tell how far it is.
struct Compressor<'a> {
    /// `None` once it is given away.
    context: Option<CCtx<'static>>,
    sink: Option<ArchiveSink>,
    /// The size of the input files.
    total: u64,
    /// How much of them is compressed.
    position: u64,
    tracker: &'a ProgressTracker,
    cancel: &'a CancelToken,
}

impl<'a> Compressor<'a> {
    fn new(
        sink: ArchiveSink,
        level: CompressionLevel,
        threads: u32,
        total: u64,
        tracker: &'a ProgressTracker,
        cancel: &'a CancelToken,
    ) -> io::Result<Self> {
        let mut context = CCtx::try_create().ok_or(io::ErrorKind::OutOfMemory)?;
        check(context.set_parameter(CParameter::CompressionLevel(level.zstd_level())))?;
        check(context.set_parameter(CParameter::ChecksumFlag(true)))?;
        // Without them it works too, but slower.
        let _ = context.set_parameter(CParameter::NbWorkers(threads));
        Ok(Self { context: Some(context), sink: Some(sink), total, position: 0, tracker, cancel })
    }

    /// Do one step, and write what comes out of it. Returns the result of the library.
    fn step(
        &mut self,
        work: impl FnOnce(&mut CCtx<'static>, &mut OutBuffer<'_, [u8]>) -> SafeResult,
    ) -> io::Result<usize> {
        self.cancel.check().map_err(io::Error::other)?;
        let (Some(context), Some(sink)) = (&mut self.context, &mut self.sink) else {
            return Err(io::Error::other("the archive is finished"));
        };
        // Small, because at the end the library only returns when it is full.
        let mut buffer = [0; 16 * 1024];
        let mut output = OutBuffer::around(&mut buffer[..]);
        let left = check(work(context, &mut output))?;
        let len = output.pos();
        // Of all that was taken in, a TAR also has headers, which are not in the total.
        let progress = context.get_frame_progression();
        let (done, taken) = (u128::from(progress.consumed), u128::from(progress.ingested.max(1)));
        let position = (u128::from(self.tracker.bytes_done()) * done / taken) as u64;
        sink.write_all(&buffer[..len])?;
        self.position = self.position.max(position);
        self.tracker.set_archive_position(self.position, self.total);
        Ok(left)
    }

    fn finish(mut self) -> io::Result<ArchiveSink> {
        while self.step(|context, output| context.end_stream(output))? > 0 {}
        self.tracker.set_archive_position(self.total, self.total);
        self.sink.take().ok_or_else(|| io::Error::other("the archive is finished"))
    }
}

impl Write for Compressor<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut input = InBuffer::around(data);
        while input.pos() == 0 && !data.is_empty() {
            self.step(|context, output| context.compress_stream(output, &mut input))?;
        }
        Ok(input.pos())
    }

    /// Only `finish` writes everything. To do it earlier would make the archive larger.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Compressor<'_> {
    /// The threads of the library cannot be interrupted, and to free its memory is to wait until
    /// each has done its part. After a cancel that can take many seconds, so nobody waits for it.
    fn drop(&mut self) {
        let context = self.context.take();
        if self.sink.is_some() {
            let thread = std::thread::Builder::new().name(THREAD_NAME.to_owned());
            // If there is no thread, it is freed here.
            let _ = thread.spawn(move || drop(context));
        }
    }
}

fn check(result: SafeResult) -> io::Result<usize> {
    result.map_err(|code| io::Error::other(zstd_safe::get_error_name(code)))
}

/// Multi-threaded Zstandard compression.
///
/// - When creating `.tar.zst` (or `.zst` from multiple inputs or a directory), streams a tar container
///   through a multi-threaded `Compressor`.
/// - When compressing a single file to `.zst`, writes a standard single-stream `.zst` frame using
///   Zstandard's native worker thread pool (`multithread(threads)`).
pub fn create_zst(
    inputs: &[std::path::PathBuf],
    output_path: &Path,
    format: ArchiveFormat,
    level: CompressionLevel,
    threads: usize,
    volume_size: Option<u64>,
    overwrite: bool,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;

    let worker_count = if threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
    } else {
        threads as u32
    };

    let use_tar = format == ArchiveFormat::TarZst || inputs.len() > 1 || inputs[0].is_dir();

    if !use_tar {
        let src = &inputs[0];
        let mut input = InputFile::open(src)?;
        let total = input.size();
        let name = src.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut skipped = Vec::new();
        tracker.set_totals(1, total);
        tracker.set_current_file(&name);

        let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
        let mut encoder = Compressor::new(sink, level, worker_count, total, tracker, cancel)?;

        let mut reader = TrackedReader::new(BufReader::new(&mut input), tracker, cancel);
        io::copy(&mut reader, &mut encoder)?;
        input.report_changes(&name, &mut skipped)?;
        tracker.inc_files(1);
        let sink = encoder.finish()?;
        let (final_path, volume_count) = sink.commit(cancel, &mut skipped)?;
        tracker.finish();

        let snap = tracker.snapshot();
        return Ok(OperationSummary {
            output_path: final_path,
            format: ArchiveFormat::Zst,
            files_processed: 1,
            bytes_processed: total,
            elapsed_ms: snap.elapsed_ms,
            average_speed_mb_s: snap.speed_mb_s,
            volume_count,
            skipped,
            unmarked_files: 0,
        });
    }

    let Inputs { items, total_bytes, mut skipped } = collect_input_items(inputs, output_path, volume_size.is_some())?;
    let file_count = items.iter().filter(|i| !i.is_dir).count() as u64;
    tracker.set_totals(file_count, total_bytes);

    let sink = ArchiveSink::create(output_path, volume_size, overwrite)?;
    let encoder = Compressor::new(sink, level, worker_count, total_bytes, tracker, cancel)?;

    let mut builder = Builder::new(encoder);
    write_tar_items(&mut builder, &items, &mut skipped, tracker, cancel)?;
    let encoder = builder.into_inner()?;
    let sink = encoder.finish()?;
    let (final_path, volume_count) = sink.commit(cancel, &mut skipped)?;

    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: final_path,
        format,
        files_processed: snap.files_done,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count,
        skipped,
        unmarked_files: 0,
    })
}

pub fn extract_zst(
    archive_path: &Path,
    dest_dir: &Path,
    overwrite: bool,
    mark: &ZoneMark,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<OperationSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    fs::create_dir_all(dest_dir)?;

    let out_name = zst_inner_name(&vol_set.logical_archive_path);
    let target = sanitize_extract_path(dest_dir, &out_name)?;
    if target.exists() && !overwrite {
        return Err(RustyRarError::AlreadyExists(target.display().to_string()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    tracker.set_totals(1, vol_set.total_size);
    tracker.set_current_file(&out_name);

    let is_new = !target.exists();
    let mut decoder =
        zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
    let mut writer = TrackedWriter::new(BufWriter::new(mark.create_file(&target)?), tracker, cancel);
    let copy_res = io::copy(&mut decoder, &mut writer);
    if copy_res.is_err() && cancel.is_cancelled() && is_new {
        let _ = fs::remove_file(&target);
    }
    copy_res?;
    writer.flush()?;

    tracker.inc_files(1);
    tracker.finish();
    let snap = tracker.snapshot();
    Ok(OperationSummary {
        output_path: dest_dir.to_path_buf(),
        format: ArchiveFormat::Zst,
        files_processed: 1,
        bytes_processed: snap.bytes_done,
        elapsed_ms: snap.elapsed_ms,
        average_speed_mb_s: snap.speed_mb_s,
        volume_count: vol_set.volume_count(),
        skipped: Vec::new(),
        unmarked_files: 0,
    })
}

pub fn test_zst(
    archive_path: &Path,
    tracker: &ProgressTracker,
    cancel: &CancelToken,
) -> Result<TestSummary, RustyRarError> {
    cancel.check()?;
    let vol_set = resolve_volume_set(archive_path)?;
    let mut dec =
        zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
    let mut sink = TrackedWriter::new(io::sink(), tracker, cancel);
    let bytes = io::copy(&mut dec, &mut sink)?;
    tracker.inc_files(1);
    tracker.finish();
    Ok(TestSummary {
        archive_path: vol_set.first_volume,
        format: ArchiveFormat::Zst,
        files_tested: 1,
        bytes_verified: bytes,
        elapsed_ms: tracker.elapsed().as_millis() as u64,
        ok: true,
    })
}

pub fn preview_zst(archive_path: &Path, entry_path: &str) -> Result<PreviewContent, RustyRarError> {
    let max_bytes = max_preview_bytes_for_entry(entry_path);
    let vol_set = resolve_volume_set(archive_path)?;
    let dec =
        zstd::stream::read::Decoder::new(BufReader::new(MultiVolumeReader::open(&vol_set)?))?;
    let mut buf = Vec::new();
    dec.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
    let total = buf.len() as u64;
    Ok(build_preview(entry_path, &buf, total))
}

fn zst_inner_name(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let lower = name.to_ascii_lowercase();
    for suffix in [".zst", ".zstd"] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return name[..name.len() - suffix.len()].to_owned();
        }
    }
    format!("{name}.out")
}
