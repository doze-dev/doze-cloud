//! The note that this server started containers, and on which engines: a file of socket paths, one a line. A start looks for the
//! containers an earlier run left only on the engines it names, so a server that never started a container never touches a
//! socket.
//!
//! One file for the server, whichever service started a container (Lambda's image functions, ECS's tasks), kept by
//! [`crate::Containers`]:
//!
//! | State | Event | Next |
//! |---|---|---|
//! | no file | a container is about to start on engine E | E listed |
//! | E listed | a container is about to start on engine F (an engine switch) | E and F listed |
//! | E listed | the sweep removed what earlier runs left on E, and this run started nothing on E | E not listed (no file when none is) |
//! | E listed | the sweep removed them, and this run started a container on E (before or during the sweep) | E still listed |
//! | E listed | the sweep could not reach E | E still listed (the next start tries again) |
//! | E listed | the sweep left something of an earlier run on E (a network with a container on it, a removal refused) | E still listed (the next start tries again) |
//! | E listed | a second sweep in one run | as the first: what this run started keeps E listed |
//! | older `lambda/` or `ecs/` marker naming E | adopted at wiring | E listed, the older file gone |
//!
//! The sweep runs once a start, so "this run started nothing on E" is the test that never drops an engine a live container is
//! on: one started just before the sweep began is this run's as much as one started during it. An ECS cluster's network is made
//! only by a task about to start, so it too is on a listed engine.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What the marker file holds and what this run noted.
#[derive(Debug, Default)]
pub(crate) struct Marked {
    /// The engines the file lists, as last read or written; `None` until then.
    listed: Option<BTreeSet<PathBuf>>,
    /// The engines this run started a container on.
    this_run: BTreeSet<PathBuf>,
}

impl Marked {
    /// Notes that a container is about to start on the engine at `socket`; the file lists it once this returns.
    pub(crate) fn starting(&mut self, file: &Path, socket: &Path) {
        self.this_run.insert(socket.to_path_buf());
        let listed = self.listed.get_or_insert_with(|| read(file));
        if listed.insert(socket.to_path_buf()) {
            write(file, listed);
        }
    }

    /// A sweep begins: the engines to look on.
    pub(crate) fn sweep_begins(&mut self, file: &Path) -> BTreeSet<PathBuf> {
        let listed = read(file);
        self.listed = Some(listed.clone());
        listed
    }

    /// A sweep ended, having removed what earlier runs left on `swept`: those engines leave the file, but for one this run started a
    /// container on.
    pub(crate) fn sweep_ended(&mut self, file: &Path, swept: &BTreeSet<PathBuf>) {
        let listed = self.listed.get_or_insert_with(|| read(file));
        let before = listed.len();
        listed.retain(|s| !swept.contains(s) || self.this_run.contains(s));
        if listed.len() != before {
            write(file, listed);
        }
    }
}

/// The engines `file` lists (none when it is not there).
pub(crate) fn read(file: &Path) -> BTreeSet<PathBuf> {
    std::fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Writes the list whole (a temporary file renamed over it), or removes the file when it is empty.
fn write(file: &Path, listed: &BTreeSet<PathBuf>) {
    let done = if listed.is_empty() {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        let text: String = listed
            .iter()
            .map(|s| format!("{}\n", s.display()))
            .collect();
        let tmp = file.with_extension("tmp");
        file.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, file))
    };
    if let Err(e) = done {
        tracing::warn!(
            "{}: {e} (containers left by a crash may not be removed at the next start)",
            file.display()
        );
    }
}

impl Marked {
    /// Folds an older marker (one a service kept in its own directory, naming one engine) into `file`, and removes it.
    pub(crate) fn adopt(&mut self, file: &Path, older: &Path) {
        self.listed = None;
        adopt(file, older);
    }
}

fn adopt(file: &Path, older: &Path) {
    let Ok(text) = std::fs::read_to_string(older) else {
        return;
    };
    let mut listed = read(file);
    listed.extend(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from),
    );
    write(file, &listed);
    if read(file) == listed
        && let Err(e) = std::fs::remove_file(older)
    {
        tracing::debug!("{}: {e}", older.display());
    }
}
