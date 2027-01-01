//! What "compress and delete" deletes: the files and folders that were there before the work and have
//! not changed since, and nothing else.

use rustyrar_core::{
    ArchiveFormat, CancelToken, OperationSummary, SkippedEntry, resolve_volume_set,
    strip_split_output_suffix,
};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The sources as they were before the archive was made.
pub struct Sources {
    inputs: Vec<PathBuf>,
    /// Everything in them. A folder comes before its content.
    entries: BTreeMap<PathBuf, Entry>,
}

/// Why the deletion has stopped.
#[derive(Debug)]
pub struct Stopped {
    /// Some of the sources are gone already.
    pub deleted_some: bool,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    /// Of a folder, these change with its content, so they are left out.
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Folder,
    Link,
    /// Such as a pipe.
    Other,
}

impl Entry {
    fn read(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        let kind = if meta.is_symlink() {
            Kind::Link
        } else if meta.is_dir() {
            Kind::Folder
        } else if meta.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let is_folder = kind == Kind::Folder;
        Ok(Self {
            kind,
            size: if is_folder { 0 } else { meta.len() },
            modified: if is_folder { None } else { meta.modified().ok() },
        })
    }
}

impl Sources {
    /// Call this before the work. An error if the new archive would be deleted with the sources.
    pub fn record(
        inputs: &[PathBuf],
        output: &Path,
        format: ArchiveFormat,
        split: bool,
        cancel: &CancelToken,
    ) -> Result<Self, String> {
        // A slash at the end of a link would lead to what is behind it.
        let inputs: Vec<PathBuf> = inputs.iter().map(|p| p.components().collect()).collect();
        if let Some(input) = inputs.iter().find(|input| is_or_holds(input, output, format, split)) {
            return Err(format!(
                "The new archive would be deleted together with '{}'. Choose another name or folder \
                 for the archive, or keep the original files",
                input.display()
            ));
        }
        let entries = walk(&inputs, cancel).map_err(|note| format!("{}: {}", note.path, note.reason))?;
        Ok(Self { inputs, entries })
    }

    /// Why the sources have to stay, now that the archive is complete. Empty if they can go.
    pub fn reasons_to_keep(&self, sum: &OperationSummary, cancel: &CancelToken) -> Vec<SkippedEntry> {
        let mut written = resolve_volume_set(&sum.output_path).map(|set| set.volumes).unwrap_or_default();
        written.push(sum.output_path.clone());
        for path in &written {
            if self.inputs.iter().any(|input| is_or_holds(input, path, sum.format, false)) {
                return vec![note(path, "is the new archive and would be deleted too")];
            }
        }
        let now = match walk(&self.inputs, cancel) {
            Ok(now) => now,
            Err(note) => return vec![note],
        };
        let mut notes = Vec::new();
        // A program for RAR can put one of them in the place of the other.
        if sum.format == ArchiveFormat::Rar {
            let mut names = HashSet::new();
            let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());
            let twice = self.inputs.iter().filter(|path| !names.insert(name(path)));
            notes.extend(twice.map(|path| note(path, "has the same name as another one, and may not be in the archive")));
        }
        for (path, entry) in &self.entries {
            match now.get(path) {
                None => notes.push(note(path, "is missing since the archive was made")),
                Some(now) if now != entry => notes.push(note(path, "was changed meanwhile")),
                Some(_) => {}
            }
        }
        let added = now.keys().filter(|path| !self.entries.contains_key(*path));
        notes.extend(added.map(|path| note(path, "was added meanwhile")));
        // An archive has a copy of what a link leads to, and a program for RAR gives no notes.
        let special = |entry: &Entry| matches!(entry.kind, Kind::Link | Kind::Other);
        let found = self.entries.iter().filter(|(_, entry)| special(entry));
        notes.extend(found.map(|(path, _)| note(path, "is a link or a special file, and may be stored in another way")));
        notes
    }

    /// Deletes the sources, up to the first one that is not as it was. A link goes, but never what it
    /// leads to, and a folder only if it is empty by then.
    pub fn delete(&self) -> Result<(), Stopped> {
        let mut deleted_some = false;
        for (path, entry) in self.entries.iter().rev() {
            let result = match Entry::read(path) {
                Ok(now) if now != *entry => Err("was changed meanwhile".to_owned()),
                Ok(_) => remove(path, entry.kind).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            match result {
                Ok(()) => deleted_some = true,
                // The same file can be an input twice, with another spelling.
                Err(_) if is_gone(path) => {}
                Err(reason) => {
                    let reason = format!("{}: {reason}", path.display());
                    return Err(Stopped { deleted_some, reason });
                }
            }
        }
        Ok(())
    }
}

fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn note(path: &Path, reason: &str) -> SkippedEntry {
    SkippedEntry { path: path.display().to_string(), reason: reason.to_owned() }
}

/// Everything in `inputs`, without following links.
fn walk(inputs: &[PathBuf], cancel: &CancelToken) -> Result<BTreeMap<PathBuf, Entry>, SkippedEntry> {
    let mut found = BTreeMap::new();
    let mut todo = inputs.to_vec();
    while let Some(path) = todo.pop() {
        let error = |e: io::Error| note(&path, &e.to_string());
        cancel.check().map_err(|e| note(&path, &e.to_string()))?;
        let entry = Entry::read(&path).map_err(error)?;
        if entry.kind == Kind::Folder {
            for child in fs::read_dir(&path).map_err(error)? {
                todo.push(child.map_err(error)?.path());
            }
        }
        found.insert(path, entry);
    }
    Ok(found)
}

fn remove(path: &Path, kind: Kind) -> io::Result<()> {
    let run = || match kind {
        Kind::Folder => fs::remove_dir(path),
        // On Windows, a link to a folder is removed like a folder.
        Kind::Link if cfg!(windows) => fs::remove_file(path).or_else(|_| fs::remove_dir(path)),
        _ => fs::remove_file(path),
    };
    #[cfg(windows)]
    if kind != Kind::Link {
        return run().or_else(|e| {
            // Windows keeps files and folders that are read-only.
            let mut permissions = fs::metadata(path)?.permissions();
            if !permissions.readonly() {
                return Err(e);
            }
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions)?;
            run()
        });
    }
    run()
}

/// Whether deleting `input` can delete the archive at `output`, or one of its volumes with `split`.
fn is_or_holds(input: &Path, output: &Path, format: ArchiveFormat, split: bool) -> bool {
    let Some(id) = id_of(input) else {
        return false;
    };
    ids_on_the_way(output).contains(&id)
        || split && volume_named_like(input, output, format).iter().any(|path| id_of(path).as_ref() == Some(&id))
}

/// The file at `output` and all folders above it, as the path is written and where it really leads.
fn ids_on_the_way(output: &Path) -> HashSet<FileId> {
    let written = std::path::absolute(output).unwrap_or_else(|_| output.to_owned());
    // The last folders can be missing still.
    let real = written.ancestors().filter_map(|path| fs::canonicalize(path).ok()).next();
    let parent = written.parent().and_then(|path| fs::canonicalize(path).ok());
    let paths = [Some(written.clone()), real, parent];
    paths.iter().flatten().flat_map(|path| path.ancestors()).filter_map(id_of).collect()
}

/// The volume of a split archive at `output` that would have the number in the name of `input`.
fn volume_named_like(input: &Path, output: &Path, format: ArchiveFormat) -> Vec<PathBuf> {
    let name = input.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let with_end = |base: &Path, end: &str| {
        let mut path = OsString::from(base);
        path.push(end);
        PathBuf::from(path)
    };
    if format != ArchiveFormat::Rar {
        // "a.zip.001"
        let Some(at) = name.rfind('.') else {
            return Vec::new();
        };
        let number = &name[at + 1..];
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Vec::new();
        }
        return vec![with_end(&strip_split_output_suffix(output), &name[at..])];
    }
    // "a.part1.rar", also if the output is named like that already or has no ending.
    let Some((rest, _)) = name.rsplit_once('.') else {
        return Vec::new();
    };
    let Some(at) = rest.rfind('.') else {
        return Vec::new();
    };
    let stem = output.with_extension("");
    let is_numbered = stem.extension().is_some_and(|end| end.to_string_lossy().starts_with("part"));
    let first = if is_numbered { stem.with_extension("") } else { stem.clone() };
    [output.to_owned(), stem, first].iter().map(|base| with_end(base, &name[at..])).collect()
}

/// Tells whether two paths lead to the same file, in any spelling. A link is a file of its own.
#[cfg(unix)]
type FileId = (u64, u64);

#[cfg(unix)]
fn id_of(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
type FileId = String;

#[cfg(not(unix))]
fn id_of(path: &Path) -> Option<FileId> {
    let path = std::path::absolute(path).ok()?;
    let real = if fs::symlink_metadata(&path).ok()?.is_symlink() {
        fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)
    } else {
        fs::canonicalize(&path).ok()?
    };
    Some(real.to_string_lossy().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustyrar_core::{CreateOptions, ProgressTracker, create_archive};
    use tempfile::TempDir;

    struct Fixture {
        tmp: TempDir,
    }

    impl Fixture {
        fn new(files: &[&str]) -> Self {
            let fx = Self { tmp: tempfile::tempdir().unwrap() };
            for file in files {
                fx.write(file, "data");
            }
            fx
        }

        fn path(&self, name: &str) -> PathBuf {
            self.tmp.path().join(name)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn record(&self, inputs: &[&str], output: &str, split: bool) -> Result<Sources, String> {
            let inputs: Vec<PathBuf> = inputs.iter().map(|name| self.path(name)).collect();
            let output = self.path(output);
            let format = rustyrar_core::detect_by_extension(&output).unwrap_or(ArchiveFormat::Rar);
            Sources::record(&inputs, &output, format, split, &CancelToken::new())
        }

        /// Record `src`, pack it to `a.zip`, and then do something else.
        fn pack(&self, meanwhile: impl FnOnce()) -> (Sources, OperationSummary) {
            let sources = self.record(&["src"], "a.zip", false).unwrap();
            let opts = CreateOptions {
                inputs: vec![self.path("src")],
                output_path: self.path("a.zip"),
                ..Default::default()
            };
            let sum = create_archive(&opts, &ProgressTracker::noop("t"), &CancelToken::new()).unwrap();
            assert!(sum.skipped.is_empty(), "{:?}", sum.skipped);
            meanwhile();
            (sources, sum)
        }
    }

    fn reasons(sources: &Sources, sum: &OperationSummary) -> Vec<String> {
        let notes = sources.reasons_to_keep(sum, &CancelToken::new());
        notes.into_iter().map(|note| format!("{}: {}", note.path, note.reason)).collect()
    }

    #[test]
    fn everything_that_was_packed_goes() {
        let fx = Fixture::new(&["src/a.txt", "src/sub/deep/b.txt", "src/sub.txt", "other.txt"]);
        fs::create_dir(fx.path("src/empty")).unwrap();
        let (sources, sum) = fx.pack(|| {});
        assert_eq!(reasons(&sources, &sum), [""; 0]);
        sources.delete().unwrap();
        assert!(!fx.path("src").exists());
        assert!(fx.path("other.txt").exists() && fx.path("a.zip").exists());
    }

    #[test]
    fn the_new_archive_must_not_be_a_source() {
        let fx = Fixture::new(&[
            "one/a.txt",
            "one.zip",
            "two/a.txt",
            "three/a.txt",
            "three.zip.001",
            "three.zip.007",
            "three.zip.bak",
            "four.part2.rar",
        ]);
        for (inputs, output, split) in [
            (&["one", "one.zip"][..], "one.zip", false),
            (&["two"], "two/two.zip", false),
            (&["two/"], "two/new/folder/two.zip", false),
            (&["two"], "three/../two/two.zip", false),
            (&["three", "three.zip.001"], "three.zip", true),
            (&["three", "three.zip.001"], "three.zip.001", true),
            (&["three.zip.007"], "three.zip", true),
            (&["four.part2.rar"], "four.rar", true),
            (&["four.part2.rar"], "four.part1.rar", true),
            (&["four.part2.rar"], "four", true),
        ] {
            let error = fx.record(inputs, output, split).err();
            assert!(
                error.as_ref().is_some_and(|e| e.contains("deleted together")),
                "{inputs:?} {output}: {error:?}"
            );
        }
        for (inputs, output, split) in [
            (&["one"][..], "one.zip", true),
            (&["three"], "three.zip", true),
            (&["three", "three.zip.001"], "three.zip", false),
            (&["three", "three.zip.001"], "other.zip", true),
            (&["three.zip.bak"], "three.zip", true),
            (&["one/a.txt"], "one/a.zip", false),
        ] {
            let error = fx.record(inputs, output, split).err();
            assert_eq!(error, None, "{inputs:?} {output}");
        }
    }

    /// Where the archive was written counts, and not only where it should have been.
    #[test]
    fn an_archive_that_was_written_into_a_source_keeps_it() {
        let fx = Fixture::new(&["src/a.txt"]);
        let (sources, mut sum) = fx.pack(|| {});
        for name in ["src/a.txt", "src/new.zip"] {
            sum.output_path = fx.path(name);
            let reasons = reasons(&sources, &sum);
            assert!(reasons[0].contains("is the new archive"), "{reasons:?}");
        }
    }

    #[test]
    fn a_change_during_the_work_keeps_the_sources() {
        let change = |change: &dyn Fn(&Fixture), path: &str, reason: &str| {
            let fx = Fixture::new(&["src/a.txt", "src/sub/b.txt"]);
            let (sources, sum) = fx.pack(|| change(&fx));
            let expected_path = path.split(['/', '\\']).fold(fx.path("src"), |p, part| p.join(part));
            let expected = format!("{}: {reason}", expected_path.display());
            assert_eq!(reasons(&sources, &sum), [expected]);
        };
        change(&|fx| fx.write("src/sub/new.txt", "new"), "sub/new.txt", "was added meanwhile");
        change(&|fx| fs::create_dir(fx.path("src/new")).unwrap(), "new", "was added meanwhile");
        change(&|fx| fx.write("src/a.txt", "longer than before"), "a.txt", "was changed meanwhile");
        // Of the same length.
        let later = |fx: &Fixture| {
            let file = fs::File::options().write(true).open(fx.path("src/a.txt")).unwrap();
            let time = file.metadata().unwrap().modified().unwrap();
            file.set_modified(time + std::time::Duration::from_secs(5)).unwrap();
        };
        change(&later, "a.txt", "was changed meanwhile");
        let missing = "is missing since the archive was made";
        change(&|fx| fs::remove_file(fx.path("src/a.txt")).unwrap(), "a.txt", missing);
    }

    /// After the last look at everything, each file is still checked before it goes.
    #[test]
    fn a_change_during_the_deletion_stops_it() {
        let fx = Fixture::new(&["src/a.txt", "src/b.txt", "src/c.txt"]);
        let (sources, sum) = fx.pack(|| {});
        assert_eq!(reasons(&sources, &sum), [""; 0]);
        fx.write("src/b.txt", "longer than before");
        let stopped = sources.delete().unwrap_err();
        assert!(stopped.deleted_some && stopped.reason.contains("b.txt: was changed"), "{stopped:?}");
        assert!(fx.path("src/a.txt").exists() && fx.path("src/b.txt").exists());

        let fx = Fixture::new(&["src/sub/a.txt"]);
        let (sources, _) = fx.pack(|| {});
        fx.write("src/sub/new.txt", "new");
        let stopped = sources.delete().unwrap_err();
        assert!(stopped.reason.contains("sub: "), "{stopped:?}");
        assert_eq!(fs::read_to_string(fx.path("src/sub/new.txt")).unwrap(), "new");
    }

    /// Also when it is given twice, and with a slash at the end.
    #[cfg(unix)]
    #[test]
    fn a_link_goes_but_not_what_it_leads_to() {
        use std::os::unix::fs::symlink;
        let fx = Fixture::new(&["src/a.txt", "outside/keep.txt"]);
        symlink(fx.path("outside"), fx.path("src/folder")).unwrap();
        symlink(fx.path("outside/keep.txt"), fx.path("src/file")).unwrap();
        symlink("outside", fx.path("link")).unwrap();
        let sources = fx.record(&["src", "src/a.txt", "link/"], "a.zip", false).unwrap();
        sources.delete().unwrap();
        for gone in ["src", "link"] {
            assert!(fs::symlink_metadata(fx.path(gone)).is_err(), "{gone}");
        }
        assert_eq!(fs::read_to_string(fx.path("outside/keep.txt")).unwrap(), "data");
    }

    #[cfg(unix)]
    #[test]
    fn links_on_the_way_to_the_archive_count() {
        use std::os::unix::fs::symlink;
        let fx = Fixture::new(&["src/a.txt", "src/old.zip", "outside/b.txt"]);
        symlink("src", fx.path("to-src")).unwrap();
        symlink("src/old.zip", fx.path("a.zip")).unwrap();
        for (input, output) in [("src", "to-src/a.zip"), ("src", "a.zip"), ("to-src", "to-src/a.zip")] {
            assert!(fx.record(&[input], output, false).is_err(), "{input} {output}");
        }
        assert!(fx.record(&["to-src"], "outside/a.zip", false).is_ok());
    }

    /// The engine makes an error of that, but another program may keep only one of them.
    #[test]
    fn two_sources_with_one_name_stay_after_a_rar() {
        let fx = Fixture::new(&["src/a.txt", "one/b.txt", "two/B.txt"]);
        let (_, mut sum) = fx.pack(|| {});
        sum.format = ArchiveFormat::Rar;
        let sources = fx.record(&["one/b.txt", "two/B.txt"], "a.rar", false).unwrap();
        let found = reasons(&sources, &sum);
        assert!(found.len() == 1 && found[0].contains("B.txt: has the same name"), "{found:?}");
        let sources = fx.record(&["one", "two"], "a.rar", false).unwrap();
        assert_eq!(reasons(&sources, &sum), [""; 0]);
    }

    /// Most disks of a Mac take these for the same name.
    #[cfg(target_os = "macos")]
    #[test]
    fn another_spelling_of_the_archive_counts() {
        let fx = Fixture::new(&["b\u{e9}.zip", "b\u{e9}.zip.002"]);
        if !fx.path("BE\u{301}.ZIP").exists() {
            return;
        }
        assert!(fx.record(&["BE\u{301}.ZIP"], "b\u{e9}.zip", false).is_err());
        assert!(fx.record(&["BE\u{301}.ZIP.002"], "b\u{e9}.zip", true).is_err());
    }

    /// It is not in the archive as a link.
    #[cfg(unix)]
    #[test]
    fn a_link_keeps_the_sources() {
        let fx = Fixture::new(&["src/a.txt"]);
        std::os::unix::fs::symlink("a.txt", fx.path("src/link")).unwrap();
        let (sources, sum) = fx.pack(|| {});
        assert!(reasons(&sources, &sum)[0].contains("link: is a link"));
    }
}
