//! The gates stamp: when `cargo xtask gates` passes, the hash of the working tree it checked goes into
//! `<git-dir>/doze-gates-ok`, and `.githooks/pre-push` lets a push through only when the pushed commit has one of those
//! trees. The hash is the tree a commit of everything in the working tree would have, taken through a temporary index
//! (`GIT_INDEX_FILE=<tmp> git add -A && git write-tree`), so the real index is never touched. The git dir is the
//! checkout's own (`git rev-parse --absolute-git-dir`), so each linked worktree has its own stamps.
//!
//! The temporary index is a copy of the real one that keeps its modification time. Git trusts an index entry's size
//! and times only when the file is older than the index; a file written in the second the index was written is read
//! again. A copy with a new time loses that: an edit that kept a file's size, made in that second, went unseen, and
//! the tree stamped was the one before the edit.
//!
//! The stamps are replaced whole (a temporary file renamed over them), under a lock, so the hook never reads half a
//! file and two runs that pass together both keep their line.
//!
//! `cargo xtask mac-check` (`mac_check.rs`) stamps the same way in `<git-dir>/doze-mac-ok`, which the hook asks for
//! when the change could reach macOS (`MAC`): CI has no macOS job. After the hash its line has what was run, a word each.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU32, Ordering};

/// A kind of stamp: the file in the git dir that holds its trees, one hash per line, newest last; and the task that
/// writes it, as its messages name it.
pub(crate) struct Stamp {
    file: &'static str,
    task: &'static str,
}

/// `cargo xtask gates`.
pub(crate) const GATES: Stamp = Stamp {
    file: "doze-gates-ok",
    task: "gates",
};
/// `cargo xtask mac-check`: the macOS checks, which CI does not run.
pub(crate) const MAC: Stamp = Stamp {
    file: "doze-mac-ok",
    task: "mac-check",
};
#[cfg(test)]
const FILE: &str = GATES.file;
/// How many are kept: enough to push a few branches checked one after another.
const KEEP: usize = 20;

fn git(dir: &Path, index: Option<&Path>, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).args(args);
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git_dir(dir: &Path) -> Option<PathBuf> {
    git(dir, None, &["rev-parse", "--absolute-git-dir"]).map(PathBuf::from)
}

/// A name in `git_dir` no other process, and no other thread of this one, is using: `<prefix>.<pid>.<n>`.
fn own_name(git_dir: &Path, prefix: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    git_dir.join(format!("{prefix}.{}.{n}", std::process::id()))
}

/// The temporary index `tree` adds to; it, and the lock file git keeps beside it while writing, are removed when
/// dropped.
struct TempIndex(PathBuf);

impl TempIndex {
    /// Starts from the real index when there is one: git then hashes only the files that changed since.
    fn new(git_dir: &Path) -> Self {
        let index = Self(own_name(git_dir, "doze-gates-index"));
        // What a killed run with this process id left behind.
        index.remove();
        if copy_index(&git_dir.join("index"), &index.0).is_err() {
            // No real index, or half a copy: git starts from an empty one and hashes every file.
            index.remove();
        }
        index
    }

    fn remove(&self) {
        fs::remove_file(&self.0).ok();
        fs::remove_file(self.0.with_added_extension("lock")).ok();
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Copies the index `from` to `to` with its modification time, which is what tells git which entries to read again
/// (the module's note). One open file gives both the bytes and the time: git replaces its index by renaming.
fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    let mut from = File::open(from)?;
    let modified = from.metadata()?.modified()?;
    let mut to = File::create_new(to)?;
    io::copy(&mut from, &mut to)?;
    to.set_modified(modified)
}

/// The hash of the tree a commit of everything in `dir`'s working tree would have (tracked and new files, less what
/// `.gitignore` leaves out). `None` outside a git checkout, or when git cannot write the tree (an unresolved merge).
pub(crate) fn tree(dir: &Path) -> Option<String> {
    let git_dir = git_dir(dir)?;
    let top = PathBuf::from(git(dir, None, &["rev-parse", "--show-toplevel"])?);
    let index = TempIndex::new(&git_dir);
    let hash = git(&top, Some(&index.0), &["add", "-A"])
        .and_then(|_| git(&top, Some(&index.0), &["write-tree"]));
    hash.filter(|h| !h.is_empty())
}

/// What the stamp of `hash` in `stamps` says was run: the words after it on its line. The gates have none.
fn words_of<'a>(stamps: &'a str, hash: &str) -> Vec<&'a str> {
    let line = stamps
        .lines()
        .rev()
        .find(|l| l.split_whitespace().next() == Some(hash));
    line.into_iter()
        .flat_map(|l| l.split_whitespace().skip(1))
        .collect()
}

/// The stamps with `hash` as the newest: on one line, and at most `KEEP` of them. The words `ran` are added to those its
/// line had, so two runs on one tree add up.
fn with(stamps: &str, hash: &str, ran: &[String]) -> String {
    let mut line = vec![hash];
    line.extend(words_of(stamps, hash));
    for word in ran {
        if !line.contains(&word.as_str()) {
            line.push(word);
        }
    }
    let line = line.join(" ");
    let mut lines: Vec<&str> = stamps
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|first| first != hash)
        })
        .collect();
    lines.push(&line);
    let skip = lines.len().saturating_sub(KEEP);
    lines
        .into_iter()
        .skip(skip)
        .map(|l| format!("{l}\n"))
        .collect()
}

/// Adds `hash` to the checkout's stamps, with the words `ran` (what mac-check ran; the gates have none). One run at a time reads them and replaces them (a lock on
/// `<file>.lock`, which stays), and the replacement is a rename, so a reader sees the old stamps or the new.
fn record(dir: &Path, stamp: &Stamp, hash: &str, ran: &[String]) -> Option<PathBuf> {
    let git_dir = git_dir(dir)?;
    let file = git_dir.join(stamp.file);
    let lock = File::create(git_dir.join(format!("{}.lock", stamp.file))).ok()?;
    // Where the filesystem has no locks the rename still keeps the file whole.
    lock.lock().ok();
    let stamps = fs::read_to_string(&file).unwrap_or_default();
    let new = own_name(&git_dir, stamp.file);
    let replaced = fs::write(&new, with(&stamps, hash, ran)).and_then(|()| fs::rename(&new, &file));
    if replaced.is_err() {
        fs::remove_file(&new).ok();
    }
    replaced.ok()?;
    Some(file)
}

/// What this checkout's stamp of `hash` says was run.
pub(crate) fn parts(dir: &Path, stamp: &Stamp, hash: &str) -> Vec<String> {
    let stamps = git_dir(dir)
        .and_then(|d| fs::read_to_string(d.join(stamp.file)).ok())
        .unwrap_or_default();
    words_of(&stamps, hash)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// After the checks `stamp` is for passed: stamp the tree, if it is the one they started on. `before` is `tree` taken before the first
/// step. A tree that changed while they ran (a rewritten Cargo.lock, an edit) was not checked as it now stands: that
/// fails, and names the files.
pub(crate) fn passed(
    dir: &Path,
    stamp: &Stamp,
    before: Option<String>,
    ran: &[String],
) -> ExitCode {
    let task = stamp.task;
    let (Some(before), Some(after)) = (before, tree(dir)) else {
        println!("{task}: no stamp (not a git checkout, or git could not write the tree)");
        return ExitCode::SUCCESS;
    };
    if before != after {
        let changed = git(dir, None, &["diff", "--name-only", &before, &after]).unwrap_or_default();
        println!(
            "{task}: passed, but the working tree changed while they ran ({}); nothing is stamped. Run them again.",
            changed.split_whitespace().collect::<Vec<_>>().join(", ")
        );
        return ExitCode::FAILURE;
    }
    match record(dir, stamp, &after, ran) {
        Some(file) => println!(
            "{task}: stamped tree {} in {} (.githooks/pre-push lets a commit of it through{})",
            after.get(..12).unwrap_or(&after),
            file.display(),
            if ran.is_empty() { "" } else { ", for what ran" }
        ),
        None => println!("{task}: could not write the stamp"),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh git repository in the temp dir with one commit; removed when dropped.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("doze-stamp-{name}-{}", std::process::id()));
            fs::remove_dir_all(&dir).ok();
            fs::create_dir_all(&dir).unwrap();
            let repo = Self(dir);
            repo.git(&["init", "-q"]);
            fs::write(repo.0.join("a.txt"), "one\n").unwrap();
            fs::write(repo.0.join(".gitignore"), "ignored/\n").unwrap();
            repo.commit("one");
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .current_dir(&self.0)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env_remove("GIT_DIR")
                .env_remove("GIT_INDEX_FILE")
                .args([
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--no-verify", "-m", message]);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn the_stamp_is_the_tree_a_commit_of_the_working_tree_has() {
        let repo = Repo::new("tree");
        assert_eq!(
            tree(&repo.0).unwrap(),
            repo.git(&["rev-parse", "HEAD^{tree}"])
        );
        // An edit, a new file, a deleted one and an ignored one: none staged.
        fs::write(repo.0.join("a.txt"), "two\n").unwrap();
        fs::create_dir_all(repo.0.join("sub")).unwrap();
        fs::write(repo.0.join("sub/new.txt"), "new\n").unwrap();
        fs::create_dir_all(repo.0.join("ignored")).unwrap();
        fs::write(repo.0.join("ignored/build.o"), "x\n").unwrap();
        let before_commit = tree(&repo.0).unwrap();
        assert_ne!(before_commit, repo.git(&["rev-parse", "HEAD^{tree}"]));
        // Taking it left the real index alone: the edit is still unstaged and the new file untracked.
        assert_eq!(repo.git(&["status", "--short"]), "M a.txt\n?? sub/");
        assert!(
            fs::read_dir(git_dir(&repo.0).unwrap())
                .unwrap()
                .flatten()
                .all(|e| {
                    !e.file_name()
                        .to_string_lossy()
                        .starts_with("doze-gates-index")
                })
        );
        // From a folder inside the checkout it is the same tree.
        assert_eq!(tree(&repo.0.join("sub")).unwrap(), before_commit);
        repo.commit("two");
        assert_eq!(before_commit, repo.git(&["rev-parse", "HEAD^{tree}"]));
        assert_eq!(repo.git(&["ls-files", "ignored"]), "");
    }

    /// The failure this guards against: `.githooks/test.sh` once had a push refused on CI, because the tree stamped
    /// was the one before an edit. Git's own index sees such an edit (the file is as new as the index, so it is read);
    /// a copy of the index with a new time did not. The times are set here, so no clock is waited for.
    #[test]
    fn an_edit_that_keeps_the_size_in_the_second_the_index_was_written_is_in_the_tree() {
        let repo = Repo::new("racy");
        // The change time cannot be set, so the test repository does not compare it.
        repo.git(&["config", "core.trustctime", "false"]);
        let file = repo.0.join("a.txt");
        let index = git_dir(&repo.0).unwrap().join("index");
        let then =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let at = |path: &Path| {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(then)
                .unwrap();
        };
        // The file, then the index that records it, written in one second.
        at(&file);
        repo.git(&["update-index", "--refresh"]);
        at(&index);
        let unedited = tree(&repo.0).unwrap();
        assert_eq!(unedited, repo.git(&["rev-parse", "HEAD^{tree}"]));
        // The edit, in that same second: "one" to "two", the same size.
        fs::write(&file, "two\n").unwrap();
        at(&file);
        let edited = tree(&repo.0).unwrap();
        assert_ne!(edited, unedited, "the edit was not seen");
        repo.commit("two");
        assert_eq!(edited, repo.git(&["rev-parse", "HEAD^{tree}"]));
    }

    #[test]
    fn no_temporary_file_is_left_in_the_git_dir() {
        let repo = Repo::new("left");
        let git_dir = git_dir(&repo.0).unwrap();
        let before = tree(&repo.0);
        assert_eq!(passed(&repo.0, &GATES, before, &[]), ExitCode::SUCCESS);
        // From a checkout with no index yet, too.
        fs::remove_file(git_dir.join("index")).unwrap();
        assert!(tree(&repo.0).is_some());
        let mut names: Vec<String> = fs::read_dir(&git_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("doze-gates"))
            .collect();
        names.sort();
        assert_eq!(names, [FILE.to_string(), format!("{FILE}.lock")]);
    }

    /// Many runs that pass at once (two terminals, or the gates of one checkout run twice): every stamp is kept, and a
    /// reader never sees part of a file.
    #[test]
    fn stamps_recorded_together_are_all_kept_and_never_read_half_written() {
        let repo = Repo::new("together");
        let file = git_dir(&repo.0).unwrap().join(FILE);
        let hash = |i: usize| format!("{i:040x}");
        let whole = |text: &str| {
            text.is_empty() || text.ends_with('\n') && text.lines().all(|l| l.len() == 40)
        };
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut reads = 0;
                while !done.load(Ordering::Relaxed) {
                    let text = fs::read_to_string(&file).unwrap_or_default();
                    assert!(whole(&text), "read half a file: {text:?}");
                    reads += 1;
                }
                reads
            });
            let writers: Vec<_> = (0..KEEP)
                .map(|i| {
                    let dir = &repo.0;
                    scope.spawn(move || record(dir, &GATES, &hash(i), &[]).unwrap())
                })
                .collect();
            for writer in writers {
                writer.join().unwrap();
            }
            done.store(true, Ordering::Relaxed);
            assert!(reader.join().unwrap() > 0);
        });
        let mut kept: Vec<String> = fs::read_to_string(&file)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        kept.sort();
        assert_eq!(kept, (0..KEEP).map(hash).collect::<Vec<_>>());
    }

    #[test]
    fn outside_a_checkout_there_is_no_tree() {
        let dir = std::env::temp_dir().join(format!("doze-stamp-none-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The temp dir could itself sit in a checkout; only assert when it does not.
        if git_dir(&dir).is_none() {
            assert_eq!(tree(&dir), None);
            assert_eq!(passed(&dir, &GATES, None, &[]), ExitCode::SUCCESS);
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_newest_stamp_is_last_and_twenty_are_kept() {
        assert_eq!(with("", "a", &[]), "a\n");
        assert_eq!(with("a\nb\n", "a", &[]), "b\na\n");
        assert_eq!(with("a\n\n b \n", "c", &[]), "a\nb\nc\n");
        let many: String = (0..30).map(|i| format!("h{i}\n")).collect();
        let kept = with(&many, "new", &[]);
        let lines: Vec<_> = kept.lines().collect();
        assert_eq!(lines.len(), KEEP);
        assert_eq!(lines.first(), Some(&"h11"));
        assert_eq!(lines.last(), Some(&"new"));
    }

    #[test]
    fn two_runs_on_one_tree_add_up_and_another_tree_starts_empty() {
        let ran = |text: &str| -> Vec<String> { text.split(' ').map(str::to_owned).collect() };
        // A line from before stamps had words holds none.
        let stamps = with("t1\nt2\n", "t1", &ran("macos-check:a"));
        assert_eq!(stamps, "t2\nt1 macos-check:a\n");
        assert!(words_of(&stamps, "t2").is_empty());
        let stamps = with(&stamps, "t1", &ran("macos-check:a macos-x"));
        assert_eq!(stamps, "t2\nt1 macos-check:a macos-x\n");
        assert!(words_of(&stamps, "t").is_empty() && words_of(&stamps, "t3").is_empty());

        let repo = Repo::new("parts");
        let before = tree(&repo.0).unwrap();
        for word in ["macos-check:a", "macos-x"] {
            let done = passed(&repo.0, &MAC, Some(before.clone()), &ran(word));
            assert_eq!(done, ExitCode::SUCCESS);
        }
        assert_eq!(parts(&repo.0, &MAC, &before), ["macos-check:a", "macos-x"]);
        assert!(parts(&repo.0, &GATES, &before).is_empty());
        fs::write(repo.0.join("a.txt"), "two\n").unwrap();
        assert!(parts(&repo.0, &MAC, &tree(&repo.0).unwrap()).is_empty());
    }

    #[test]
    fn passing_stamps_the_tree_and_a_tree_that_moved_is_not_stamped() {
        let repo = Repo::new("passed");
        let file = git_dir(&repo.0).unwrap().join(FILE);
        let before = tree(&repo.0);
        assert_eq!(
            passed(&repo.0, &GATES, before.clone(), &[]),
            ExitCode::SUCCESS
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{}\n", before.clone().unwrap())
        );
        // Cargo.lock rewritten while the gates ran: they checked a tree that is gone.
        fs::write(repo.0.join("Cargo.lock"), "moved\n").unwrap();
        assert_eq!(
            passed(&repo.0, &GATES, before.clone(), &[]),
            ExitCode::FAILURE
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{}\n", before.unwrap())
        );
        // Run again on the tree as it stands: stamped, after the first.
        assert_eq!(
            passed(&repo.0, &GATES, tree(&repo.0), &[]),
            ExitCode::SUCCESS
        );
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 2);
    }

    /// `.githooks/pre-push` against stamps made the same way, in a temporary repository (`.githooks/test.sh`).
    #[test]
    #[cfg(unix)]
    fn the_pre_push_hook_passes_its_shell_test() {
        let out = Command::new("sh")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../.githooks/test.sh"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
