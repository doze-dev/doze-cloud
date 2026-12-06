//! The gates stamp: when `cargo xtask gates` passes, the hash of the working tree it checked goes into
//! `<git-dir>/doze-gates-ok`, and `.githooks/pre-push` lets a push through only when the pushed commit has one of those
//! trees. The hash is the tree a commit of everything in the working tree would have, taken through a temporary index
//! (`GIT_INDEX_FILE=<tmp> git add -A && git write-tree`), so the real index is never touched. The git dir is the
//! checkout's own (`git rev-parse --absolute-git-dir`), so each linked worktree has its own stamps.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The stamps, one tree hash per line, newest last.
const FILE: &str = "doze-gates-ok";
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

/// The hash of the tree a commit of everything in `dir`'s working tree would have (tracked and new files, less what
/// `.gitignore` leaves out). `None` outside a git checkout, or when git cannot write the tree (an unresolved merge).
pub(crate) fn tree(dir: &Path) -> Option<String> {
    let git_dir = git_dir(dir)?;
    let top = PathBuf::from(git(dir, None, &["rev-parse", "--show-toplevel"])?);
    let index = git_dir.join(format!("doze-gates-index.{}", std::process::id()));
    // Start from the real index when there is one: git then hashes only the files that changed since.
    let _ = fs::copy(git_dir.join("index"), &index);
    let hash = git(&top, Some(&index), &["add", "-A"])
        .and_then(|_| git(&top, Some(&index), &["write-tree"]));
    let _ = fs::remove_file(&index);
    hash.filter(|h| !h.is_empty())
}

/// The stamps with `hash` added as the newest: once, and at most `KEEP` of them.
fn with(stamps: &str, hash: &str) -> String {
    let mut lines: Vec<&str> = stamps
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != hash)
        .collect();
    lines.push(hash);
    let skip = lines.len().saturating_sub(KEEP);
    lines
        .into_iter()
        .skip(skip)
        .map(|l| format!("{l}\n"))
        .collect()
}

fn record(dir: &Path, hash: &str) -> Option<PathBuf> {
    let file = git_dir(dir)?.join(FILE);
    let stamps = fs::read_to_string(&file).unwrap_or_default();
    fs::write(&file, with(&stamps, hash)).ok()?;
    Some(file)
}

/// After the gates passed: stamp the tree, if it is the one they started on. `before` is `tree` taken before the first
/// step. A tree that changed while they ran (a rewritten Cargo.lock, an edit) was not checked as it now stands: that
/// fails, and names the files.
pub(crate) fn passed(dir: &Path, before: Option<String>) -> ExitCode {
    let (Some(before), Some(after)) = (before, tree(dir)) else {
        println!("gates: no stamp (not a git checkout, or git could not write the tree)");
        return ExitCode::SUCCESS;
    };
    if before != after {
        let changed = git(dir, None, &["diff", "--name-only", &before, &after]).unwrap_or_default();
        println!(
            "gates: passed, but the working tree changed while they ran ({}); nothing is stamped. Run them again.",
            changed.split_whitespace().collect::<Vec<_>>().join(", ")
        );
        return ExitCode::FAILURE;
    }
    match record(dir, &after) {
        Some(file) => println!(
            "gates: stamped tree {} in {} (.githooks/pre-push lets a commit of it through)",
            after.get(..12).unwrap_or(&after),
            file.display()
        ),
        None => println!("gates: could not write the stamp"),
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
            let _ = fs::remove_dir_all(&dir);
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
            let _ = fs::remove_dir_all(&self.0);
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

    #[test]
    fn outside_a_checkout_there_is_no_tree() {
        let dir = std::env::temp_dir().join(format!("doze-stamp-none-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The temp dir could itself sit in a checkout; only assert when it does not.
        if git_dir(&dir).is_none() {
            assert_eq!(tree(&dir), None);
            assert_eq!(passed(&dir, None), ExitCode::SUCCESS);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_stamp_is_last_and_twenty_are_kept() {
        assert_eq!(with("", "a"), "a\n");
        assert_eq!(with("a\nb\n", "a"), "b\na\n");
        assert_eq!(with("a\n\n b \n", "c"), "a\nb\nc\n");
        let many: String = (0..30).map(|i| format!("h{i}\n")).collect();
        let kept = with(&many, "new");
        let lines: Vec<_> = kept.lines().collect();
        assert_eq!(lines.len(), KEEP);
        assert_eq!(lines.first(), Some(&"h11"));
        assert_eq!(lines.last(), Some(&"new"));
    }

    #[test]
    fn passing_stamps_the_tree_and_a_tree_that_moved_is_not_stamped() {
        let repo = Repo::new("passed");
        let file = git_dir(&repo.0).unwrap().join(FILE);
        let before = tree(&repo.0);
        assert_eq!(passed(&repo.0, before.clone()), ExitCode::SUCCESS);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{}\n", before.clone().unwrap())
        );
        // Cargo.lock rewritten while the gates ran: they checked a tree that is gone.
        fs::write(repo.0.join("Cargo.lock"), "moved\n").unwrap();
        assert_eq!(passed(&repo.0, before.clone()), ExitCode::FAILURE);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{}\n", before.unwrap())
        );
        // Run again on the tree as it stands: stamped, after the first.
        assert_eq!(passed(&repo.0, tree(&repo.0)), ExitCode::SUCCESS);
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
