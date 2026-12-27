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
//! | another, and the folder there has the label too | any | one of two | a new one |
//! | another | this folder's | renamed | kept |
//! | another | another folder's | a copy (its original may be anywhere, or gone) | a new one |
//! | another | none (Windows) | moved | kept |
//!
//! So two folders that are both there do not share a label, but for what neither can tell: a backup is put back, its original is still
//! there under another name, and the original was used under that name before, or the backup is renamed before the original is used
//! again. And, on Windows, a copy and its original both renamed.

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
        Ok(Some(k)) if k.stays(&here, me, is_folder_of) => k.scope,
        Ok(Some(k)) => {
            tracing::warn!(
                "this data folder is a copy of the one at {0}, so its ECS tasks have shared volumes of their own, which start empty; nothing is removed. If it was moved here and the other is gone, stop doze-cloud, write {1} over the first line of {FILE} in this folder, and start again: the volumes are there as before",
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Kept {
    scope: String,
    path: String,
    identity: Option<Identity>,
}

impl Kept {
    /// Whether the folder `me`, at `here`, in which the file is, keeps its label; `has` says whether the folder at a path has a label.
    fn stays(&self, here: &str, me: Option<Identity>, has: impl Fn(&Path, &str) -> bool) -> bool {
        if self.path == here {
            return true;
        }
        // WHY: the number on the disk alone. A disk may get another number when the machine starts.
        let copied =
            matches!((self.identity, me), (Some(was), Some(is)) if was.folder != is.folder);
        !copied && !has(Path::new(&self.path), &self.scope)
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

    /// Before: `mv data data-old; cp -Rp data-old data`, and both kept the label, so each start removed the other's containers.
    #[cfg(unix)]
    #[test]
    fn a_copy_put_where_the_original_was_and_the_original_differ() {
        for original_first in [true, false] {
            let at = tempfile::tempdir().unwrap();
            let data = folder(at.path(), "data", &[]);
            let label = of(&data);
            let old = at.path().join("data-old");
            std::fs::rename(&data, &old).unwrap();
            let copy = folder(at.path(), "data", &[]);
            std::fs::copy(old.join(FILE), copy.join(FILE)).unwrap();
            let (first, second) = if original_first {
                (&old, &copy)
            } else {
                (&copy, &old)
            };
            let labels = (of(first), of(second));
            assert_ne!(labels.0, labels.1);
            assert_eq!(
                of(&copy),
                label,
                "what is at the path the label was last used at"
            );
            assert_eq!((of(first), of(second)), labels, "and again");
        }
    }

    /// A disk that got another number when the machine started is no other disk; a folder on another disk is another folder.
    #[cfg(unix)]
    #[test]
    fn the_number_of_the_disk_says_nothing() {
        let at = tempfile::tempdir().unwrap();
        let here = folder(at.path(), "a", &[]);
        let me = Identity::of(&std::fs::canonicalize(&here).unwrap()).unwrap();
        let text = |folder: u64| format!("0123456789abcdef\n/no/such/folder\n1 {folder}\n");
        std::fs::write(here.join(FILE), text(me.folder)).unwrap();
        assert_eq!(of(&here), "0123456789abcdef");
        std::fs::write(here.join(FILE), text(me.folder + 1)).unwrap();
        assert_ne!(of(&here), "0123456789abcdef");
    }

    /// Folders by their place, on paper: what each is, what its file holds, and whether it was started since it came to its place.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
    struct World {
        at: std::collections::BTreeMap<&'static str, (u64, Kept)>,
        made: u64,
    }

    impl World {
        fn start(&mut self, place: &'static str) {
            let (folder, kept) = self.at[place].clone();
            let me = Identity { disk: 1, folder };
            let has = |p: &Path, scope: &str| {
                self.at
                    .iter()
                    .any(|(q, (_, k))| Path::new(q) == p && k.scope == scope)
            };
            let scope = if kept.stays(place, Some(me), has) {
                kept.scope
            } else {
                self.made += 1;
                format!("label {}", self.made)
            };
            let now = Kept {
                scope,
                path: place.to_owned(),
                identity: Some(me),
            };
            self.at.insert(place, (folder, now));
        }

        /// Every world one step away: a rename, a copy, a removal or a start.
        fn steps(&self) -> Vec<(String, Self)> {
            let mut out = Vec::new();
            for (&from, (folder, kept)) in &self.at {
                let mut step = |what: String, change: &dyn Fn(&mut Self)| {
                    let mut next = self.clone();
                    change(&mut next);
                    out.push((what, next));
                };
                step(format!("start {from}"), &|w| w.start(from));
                step(format!("rm {from}"), &|w| drop(w.at.remove(from)));
                for to in ["a", "b", "c"]
                    .into_iter()
                    .filter(|to| !self.at.contains_key(to))
                {
                    step(format!("mv {from} {to}"), &|w| {
                        w.at.remove(from);
                        w.at.insert(to, (*folder, kept.clone()));
                    });
                    step(format!("cp {from} {to}"), &|w| {
                        w.made += 1;
                        w.at.insert(to, (100 + w.made, kept.clone()));
                    });
                }
            }
            out
        }

        /// What cannot be told: a backup was put back, so the copy is taken for the folder, and its original is still there, and neither's
        /// file names the place of the other.
        fn cannot_tell(&self) -> bool {
            let folders: Vec<_> = self.at.iter().collect();
            let own = |(place, (folder, k)): &(&&str, &(u64, Kept))| {
                k.path == **place || k.identity.is_some_and(|i| i.folder == *folder)
            };
            folders.iter().any(|x| {
                folders.iter().any(|y| {
                    x.0 != y.0
                        && x.1.1.scope == y.1.1.scope
                        && own(x)
                        && own(y)
                        && x.1.1.path != **y.0
                        && y.1.1.path != **x.0
                })
            })
        }
    }

    /// Every order of six renames, copies, removals and starts, then a start of all there is, in both directions: no two share a label.
    #[test]
    fn two_folders_that_are_both_there_never_share_a_label() {
        let mut first = World::default();
        let kept = Kept {
            scope: "label 0".into(),
            path: "a".into(),
            identity: Some(Identity { disk: 1, folder: 1 }),
        };
        first.at.insert("a", (1, kept));
        let mut seen = std::collections::HashSet::from([first.clone()]);
        let mut now = vec![(Vec::new(), first)];
        for _ in 0..6 {
            let mut next = Vec::new();
            for (how, world) in now {
                for (what, w) in world.steps() {
                    if w.cannot_tell() || !seen.insert(w.clone()) {
                        continue;
                    }
                    let mut how: Vec<String> = how.clone();
                    how.push(what);
                    let places: Vec<_> = w.at.keys().copied().collect();
                    for backwards in [false, true] {
                        let mut all = w.clone();
                        let mut order = places.clone();
                        if backwards {
                            order.reverse();
                        }
                        order.iter().for_each(|p| all.start(p));
                        let labels: std::collections::HashSet<_> =
                            all.at.values().map(|(_, k)| &k.scope).collect();
                        assert_eq!(
                            labels.len(),
                            places.len(),
                            "{how:?}, started {order:?}: {all:?}"
                        );
                    }
                    next.push((how, w));
                }
            }
            now = next;
        }
        assert!(seen.len() > 1000, "{}", seen.len());
    }

    #[test]
    fn nothing_is_made_for_a_folder_that_is_not_there() {
        let at = tempfile::tempdir().unwrap();
        let none = at.path().join("none");
        assert_eq!(of(&none), of(&none));
        assert!(!none.exists());
    }
}
