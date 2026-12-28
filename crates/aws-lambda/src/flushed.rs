//! Getting unpacked code to the disk. The archive is flushed before a record names the code; its files (a Node package has thousands)
//! are flushed in the background, and until they are the tree holds a marker, [`UNFLUSHED`]. A power cut in between can leave files
//! that are there by name and empty: a start that finds the marker unpacks the archive again.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use doze_fs::fs::{RealFs, create_dirs_durably, write_durably};

/// In a tree whose files may not all be on disk.
const UNFLUSHED: &str = "unflushed";
/// The archive, beside the unpacked `root`.
pub(crate) const ARCHIVE: &str = "code.zip";

/// The trees this process unpacked and has not flushed: whole as long as it runs, whatever their marker says to a region that is
/// opened again, and maybe in use by a function's process.
static OURS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn ours() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> {
    OURS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Makes the directory of a tree about to be unpacked, with its marker and its archive, all on disk.
pub(crate) fn begin(dir: &Path, archive: &[u8]) -> io::Result<()> {
    create_dirs_durably(&RealFs, dir)?;
    ours().insert(dir.to_path_buf());
    write_durably(&RealFs, &dir.join(UNFLUSHED), b"")?;
    write_durably(&RealFs, &dir.join(ARCHIVE), archive)
}

/// Forgets a tree that could not be unpacked, and removes it.
pub(crate) fn abandon(dir: &Path) {
    drop(std::fs::remove_dir_all(dir));
    ours().remove(dir);
}

/// Flushes the files of an unpacked tree on a blocking thread (inline when there is no runtime: a test), then takes its marker away.
pub(crate) fn finish_later(dir: PathBuf) {
    let finish = move || {
        // WHY: a tree that could not be flushed (or was swept meanwhile) keeps its marker, and is unpacked again at the next start.
        if let Err(e) = flush_tree(&dir.join("root"))
            .and_then(|()| disk_flush(&dir))
            .and_then(|()| std::fs::remove_file(dir.join(UNFLUSHED)))
        {
            tracing::debug!("the code in {} was not flushed: {e}", dir.display());
        }
        ours().remove(&dir);
    };
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn(doze_runtime::heavy(finish))),
        Err(_) => finish(),
    }
}

/// At a region's start: the trees of `ids` an earlier process unpacked and did not flush are unpacked again from their archive.
pub(crate) fn unpack_again(base: &Path, ids: &BTreeSet<String>) {
    for id in ids.iter().filter(|id| !id.is_empty()) {
        let dir = base.join("code").join(id);
        if !dir.join(UNFLUSHED).exists() || ours().contains(&dir) {
            continue;
        }
        match again(&dir) {
            Ok(()) => {
                ours().insert(dir.clone());
                finish_later(dir);
            }
            Err(e) => {
                tracing::warn!(
                    "Lambda could not unpack the code in {} again: {e}",
                    dir.display()
                );
            }
        }
    }
}

fn again(dir: &Path) -> io::Result<()> {
    let archive = std::fs::read(dir.join(ARCHIVE))?;
    let (root, fresh) = (dir.join("root"), dir.join("root.new"));
    remove(&fresh)?;
    crate::zipread::extract(&archive, &fresh)
        .map_err(|e| io::Error::other(format!("the archive cannot be unpacked ({e:?})")))?;
    remove(&root)?;
    std::fs::rename(&fresh, &root)
}

fn remove(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Flushes every file below `dir`, and the directories that name them.
fn flush_tree(dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            flush_tree(&entry.path())?;
        } else {
            flush(&entry.path())?;
        }
    }
    flush_dir(dir)
}

/// WHY not `File::sync_all`: on macOS it empties the drive's own cache, for each of thousands of files. [`disk_flush`] does that once.
#[cfg(unix)]
fn flush(path: &Path) -> io::Result<()> {
    Ok(rustix::fs::fsync(std::fs::File::open(path)?)?)
}

/// Windows flushes only a file open for writing.
#[cfg(not(unix))]
fn flush(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

#[cfg(unix)]
fn flush_dir(dir: &Path) -> io::Result<()> {
    flush(dir)
}

/// Windows has no flush of a directory.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "it can fail on Unix")]
fn flush_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// Everything flushed so far out of the drive's own cache too.
fn disk_flush(dir: &Path) -> io::Result<()> {
    if cfg!(unix) {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}
