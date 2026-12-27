//! Which containers, networks and volumes on an engine are this data folder's: a label they carry, kept in the folder
//! (`containers-scope`), so they stay its own when the folder is moved or renamed. A shared volume holds a task's data: under
//! another label a cluster would start with empty ones.
//!
//! The file holds the label, and the path and the identity (its disk's number and its own on it; not on Windows) the folder had when it
//! was last used. A copy takes a label of its own, or the two servers would remove each other's containers.
//!
//! | The path in the file | The identity in it | So the folder is | Its label |
//! |---|---|---|---|
//! | is this folder's | any (a backup put back is another folder) | the same | kept |
//! | another | this folder's | renamed | kept |
//! | another | another folder's, on the same disk | a copy | a new one |
//! | another | none, or on another disk | a copy if the one at that path still has the label, else moved | a new one, or kept |

use std::path::Path;

use doze_fs::fs::{RealFs, write_durably};

const FILE: &str = "containers-scope";

/// The label of the folder `data`. A folder that is not there (nothing is made) has the one its path gives.
pub(super) fn of(data: &Path) -> String {
    let canonical = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let here = canonical.to_string_lossy().into_owned();
    let from_path = hash(&here);
    if !canonical.is_dir() {
        return from_path;
    }
    let me = Identity::of(&canonical);
    let scope = match kept(&canonical) {
        Ok(Some(k)) if k.path == here && k.identity == me => return k.scope,
        Ok(Some(k)) if k.path == here || !k.is_of_another(me) => k.scope,
        Ok(Some(k)) => {
            tracing::info!(
                "this data folder is a copy of the one at {}: the containers and volumes of its tasks are its own (their label was {})",
                k.path,
                k.scope
            );
            aws_seal::random::hex(8).unwrap_or_else(|_| from_path.clone())
        }
        // Before this file the label was made from the path, which what an older doze-cloud left on the engine carries.
        Ok(None) if ["ecs", "lambda"].iter().any(|s| canonical.join(s).is_dir()) => {
            from_path.clone()
        }
        Ok(_) => aws_seal::random::hex(8).unwrap_or_else(|_| from_path.clone()),
        Err(e) => {
            tracing::warn!(
                "{FILE} in the data folder cannot be read ({e}), so the shared volumes of ECS tasks are looked for by the folder's path and may start empty. Nothing is removed: stop doze-cloud, put {FILE} back from a copy of the folder, and start again; without a copy, delete the file, and the folder's volumes are looked for by its path from then on"
            );
            return from_path;
        }
    };
    let mut text = format!("{scope}\n{here}\n");
    if let Some(Identity { disk, folder }) = me {
        text.push_str(&format!("{disk} {folder}\n"));
    }
    if let Err(e) = write_durably(&RealFs, &canonical.join(FILE), text.as_bytes()) {
        tracing::warn!(
            "{FILE} could not be written in the data folder, so containers and volumes carry the folder's path: {e}"
        );
        return from_path;
    }
    scope
}

/// What a folder is on its disk, whatever its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    disk: u64,
    folder: u64,
}

impl Identity {
    #[cfg(unix)]
    fn of(data: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let m = std::fs::metadata(data).ok()?;
        Some(Self {
            disk: m.dev(),
            folder: m.ino(),
        })
    }

    #[cfg(not(unix))]
    const fn of(_: &Path) -> Option<Self> {
        None
    }

    fn read(line: &str) -> Option<Self> {
        let (disk, folder) = line.split_once(' ')?;
        Some(Self {
            disk: disk.parse().ok()?,
            folder: folder.parse().ok()?,
        })
    }
}

/// What the file holds.
struct Kept {
    scope: String,
    path: String,
    identity: Option<Identity>,
}

impl Kept {
    /// Whether the file, found in the folder `me` whose path is not the one it names, was copied there.
    fn is_of_another(&self, me: Option<Identity>) -> bool {
        match (self.identity, me) {
            (Some(was), Some(is)) if was.disk == is.disk => was.folder != is.folder,
            // WHY: a disk may get another number when the machine starts, so another number says nothing.
            _ => is_folder_of(Path::new(&self.path), &self.scope),
        }
    }
}

/// What `data` holds.
fn kept(data: &Path) -> std::io::Result<Option<Kept>> {
    let text = match std::fs::read_to_string(data.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut lines = text.lines();
    let scope = lines.next().unwrap_or_default().to_owned();
    if scope.len() != 16 || !scope.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(std::io::Error::other("it does not hold a label"));
    }
    Ok(Some(Kept {
        scope,
        path: lines.next().unwrap_or_default().to_owned(),
        identity: lines.next().and_then(Identity::read),
    }))
}

/// Whether `path` is a data folder with the label `scope`.
fn is_folder_of(path: &Path, scope: &str) -> bool {
    matches!(kept(path), Ok(Some(held)) if held.scope == scope)
}

/// FNV-1a: a stable name for the folder, not a secret.
fn hash(path: &str) -> String {
    let scope = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{scope:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(at: &Path, name: &str, with: &[&str]) -> std::path::PathBuf {
        let dir = at.join(name);
        std::fs::create_dir(&dir).unwrap();
        for sub in with {
            std::fs::create_dir(dir.join(sub)).unwrap();
        }
        dir
    }

    /// Before: the label was the path's alone, so a renamed folder's clusters started with empty shared volumes.
    #[test]
    fn a_renamed_folder_keeps_its_label() {
        let at = tempfile::tempdir().unwrap();
        let first = folder(at.path(), "doze-aws-data", &["ecs"]);
        let label = of(&first);
        assert_eq!(
            label,
            hash(&std::fs::canonicalize(&first).unwrap().to_string_lossy()),
            "what an older doze-cloud left carries the path's label"
        );
        let second = at.path().join("doze-cloud-aws-data");
        std::fs::rename(&first, &second).unwrap();
        assert_eq!(of(&second), label);
        assert_eq!(of(&second), label, "and again");
        // A folder made where the first one was is another one.
        let other = folder(at.path(), "doze-aws-data", &[]);
        assert_ne!(of(&other), label);
        assert_eq!(of(&second), label);
    }

    #[test]
    fn a_copy_gets_a_label_of_its_own() {
        let at = tempfile::tempdir().unwrap();
        let first = folder(at.path(), "a", &[]);
        let label = of(&first);
        let copy = folder(at.path(), "b", &[]);
        std::fs::copy(first.join(FILE), copy.join(FILE)).unwrap();
        let theirs = of(&copy);
        assert_ne!(theirs, label);
        assert_eq!(of(&copy), theirs);
        assert_eq!(of(&first), label);
    }

    /// Before: the copy found nothing where its file said the folder was, took itself for that folder, moved, and kept the label too.
    #[cfg(unix)]
    #[test]
    fn a_copy_and_the_original_renamed_after_it_differ() {
        let at = tempfile::tempdir().unwrap();
        let first = folder(at.path(), "a", &[]);
        let label = of(&first);
        let copy = folder(at.path(), "b", &[]);
        std::fs::copy(first.join(FILE), copy.join(FILE)).unwrap();
        let moved = at.path().join("c");
        std::fs::rename(&first, &moved).unwrap();
        let theirs = of(&copy);
        assert_ne!(theirs, label);
        assert_eq!(of(&moved), label);
        assert_eq!(of(&copy), theirs);
    }

    /// A file without the folder's identity (made by an earlier build, or on Windows) goes by the paths, and gets it.
    #[test]
    fn a_file_of_two_lines_is_read_and_completed() {
        let at = tempfile::tempdir().unwrap();
        let first = folder(at.path(), "a", &[]);
        let here = std::fs::canonicalize(&first).unwrap();
        let two = format!("0123456789abcdef\n{}\n", here.display());
        std::fs::write(first.join(FILE), &two).unwrap();
        assert_eq!(of(&first), "0123456789abcdef");
        let text = std::fs::read_to_string(first.join(FILE)).unwrap();
        assert!(text.starts_with(&two));
        assert_eq!(text.lines().count(), if cfg!(unix) { 3 } else { 2 });
    }

    /// Another disk, or a disk that got another number at a restart of the machine: the paths decide.
    #[cfg(unix)]
    #[test]
    fn a_folder_brought_from_another_disk_keeps_its_label() {
        let at = tempfile::tempdir().unwrap();
        let here = folder(at.path(), "a", &[]);
        let text = "0123456789abcdef\n/no/such/folder\n1 2\n";
        std::fs::write(here.join(FILE), text).unwrap();
        assert_eq!(of(&here), "0123456789abcdef");
    }

    #[test]
    fn nothing_is_made_for_a_folder_that_is_not_there() {
        let at = tempfile::tempdir().unwrap();
        let none = at.path().join("none");
        assert_eq!(of(&none), of(&none));
        assert!(!none.exists());
    }
}
