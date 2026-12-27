//! Which containers, networks and volumes on an engine are this data folder's: a label they carry, kept in the folder
//! (`containers-scope`), so they stay its own when the folder is moved or renamed. A shared volume holds a task's data: under
//! another label a cluster would start with empty ones.
//!
//! The file holds the label and the path the folder had when it was last used. A folder whose path is another, while the one named
//! there still holds the same label, is a copy: it takes a label of its own, or the two servers would remove each other's containers.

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
    let scope = match kept(&canonical) {
        Ok(Some((scope, path))) if path == here => return scope,
        Ok(Some((scope, path))) if !is_folder_of(Path::new(&path), &scope) => scope,
        // Before this file the label was made from the path, which what an older doze-cloud left on the engine carries.
        Ok(None) if ["ecs", "lambda"].iter().any(|s| canonical.join(s).is_dir()) => {
            from_path.clone()
        }
        Ok(_) => aws_seal::random::hex(8).unwrap_or_else(|_| from_path.clone()),
        Err(e) => {
            tracing::warn!(
                "{FILE} in the data folder cannot be read, so containers and volumes are looked for by the folder's path: {e}"
            );
            return from_path;
        }
    };
    if let Err(e) = write_durably(
        &RealFs,
        &canonical.join(FILE),
        format!("{scope}\n{here}\n").as_bytes(),
    ) {
        tracing::warn!(
            "{FILE} could not be written in the data folder, so containers and volumes carry the folder's path: {e}"
        );
        return from_path;
    }
    scope
}

/// The label and the path `data` holds.
fn kept(data: &Path) -> std::io::Result<Option<(String, String)>> {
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
    Ok(Some((scope, lines.next().unwrap_or_default().to_owned())))
}

/// Whether `path` is a data folder with the label `scope`.
fn is_folder_of(path: &Path, scope: &str) -> bool {
    matches!(kept(path), Ok(Some((held, _))) if held == scope)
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

    #[test]
    fn nothing_is_made_for_a_folder_that_is_not_there() {
        let at = tempfile::tempdir().unwrap();
        let none = at.path().join("none");
        assert_eq!(of(&none), of(&none));
        assert!(!none.exists());
    }
}
