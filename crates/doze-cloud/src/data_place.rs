//! Which data `doze-cloud aws data` is about: a folder, and the running doze-cloud that has it, if one does. It is settled before
//! anything is read or removed, from what the person named (a flag, a variable, the config file) and what the servers say of
//! themselves. What was named is what is meant: a server at the address looked at with another folder than the one named is refused,
//! and so is a folder whose server is not at the address named.

use std::path::{Path, PathBuf};

use crate::config::{Config, Source, display_path};
use crate::instance::{self, Instance, endpoint_of};

/// The folder, and its server.
#[derive(Debug)]
pub(crate) struct Place {
    pub(crate) dir: PathBuf,
    pub(crate) server: Option<Instance>,
}

impl Place {
    /// `./doze-cloud-aws-data`, and whose it is when a server has it.
    pub(crate) fn said(&self) -> String {
        let dir = shown(&self.dir);
        match &self.server {
            Some(i) => format!(
                "{dir}, the folder of the running doze-cloud at {}",
                i.public_endpoint()
            ),
            None => dir,
        }
    }
}

fn shown(dir: &Path) -> String {
    display_path(dir, &std::env::current_dir().unwrap_or_default())
}

/// What finding was given: what the person named, and what answers.
struct Asked<'a> {
    dir: &'a Path,
    dir_named: bool,
    /// The address, and whether the person named it (port 0 names none).
    at: String,
    at_named: bool,
    /// The server that holds `dir`.
    holder: Option<Instance>,
}

/// The place `cfg` means.
///
/// # Errors
/// What was named does not fit together; the text says what is where, and what to type for either.
pub(crate) fn of(cfg: &Config) -> Result<Place, String> {
    let named = |key: &str| cfg.get(key).is_some_and(|s| s.source != Source::Default);
    let dir = cfg.data_dir();
    let listen = cfg.text("listen").parse::<std::net::SocketAddr>().ok();
    let asked = Asked {
        dir: &dir,
        dir_named: named("data-dir"),
        at: listen.map(endpoint_of).unwrap_or_default(),
        at_named: named("listen") && listen.is_some_and(|l| l.port() != 0),
        holder: instance::running(&dir),
    };
    let server = settle(asked, || crate::locate::by_health(cfg))?;
    Ok(match server {
        Some(i) => Place {
            dir: PathBuf::from(&i.data_dir),
            server: Some(i),
        },
        None => Place { dir, server: None },
    })
}

fn settle(
    asked: Asked<'_>,
    answers: impl FnOnce() -> Option<Instance>,
) -> Result<Option<Instance>, String> {
    if let Some(holder) = asked.holder {
        if !asked.at_named || holder.endpoint == asked.at {
            return Ok(Some(holder));
        }
        return match answers() {
            Some(i) if same(Path::new(&i.data_dir), asked.dir) => Ok(Some(i)),
            Some(i) if !asked.dir_named => Ok(Some(i)),
            Some(i) => Err(other_folder(&asked.at, &i, asked.dir)),
            None => Err(format!(
                "no doze-cloud answers at {}, and {} is in use by the one at {}. Nothing was read or removed.\n  For that one:  --listen {}",
                asked.at,
                shown(asked.dir),
                holder.public_endpoint(),
                address(&holder)
            )),
        };
    }
    match answers() {
        Some(i) if asked.dir_named && !same(Path::new(&i.data_dir), asked.dir) => {
            Err(other_folder(&asked.at, &i, asked.dir))
        }
        found => Ok(found),
    }
}

fn address(i: &Instance) -> &str {
    i.endpoint.trim_start_matches("http://")
}

fn other_folder(at: &str, i: &Instance, dir: &Path) -> String {
    format!(
        "the doze-cloud at {at} keeps its data in {}, not in {}. Nothing was read or removed.\n  \
         For the running one's:  --data-dir {}\n  For {}, with no server:  --listen 127.0.0.1:0 --data-dir {}",
        shown(Path::new(&i.data_dir)),
        shown(dir),
        i.data_dir,
        shown(dir),
        dir.display(),
    )
}

/// Whether two paths are one folder, however each is written.
fn same(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const HERE: &str = "http://127.0.0.1:4566";
    const THERE: &str = "http://127.0.0.1:4666";

    fn server(endpoint: &str, dir: &str) -> Instance {
        Instance {
            endpoint: endpoint.into(),
            data_dir: dir.into(),
            ..Instance::default()
        }
    }

    /// The folder settled on (`None`: the folder asked for, with no server), or the refusal.
    fn settled(
        (dir_named, at_named): (bool, bool),
        holder: Option<&str>,
        answers: Option<&str>,
    ) -> Result<Option<String>, String> {
        let asked = Asked {
            dir: Path::new("/mine"),
            dir_named,
            at: HERE.into(),
            at_named,
            holder: holder.map(|at| server(at, "/mine")),
        };
        settle(asked, || answers.map(|dir| server(HERE, dir))).map(|i| i.map(|i| i.data_dir))
    }

    #[test]
    fn what_was_named_is_what_is_meant_or_it_is_refused() {
        let mine = Ok(Some("/mine".to_owned()));
        let theirs = Ok(Some("/theirs".to_owned()));
        for dir_named in [false, true] {
            // Nothing runs: the folder.
            assert_eq!(settled((dir_named, false), None, None), Ok(None));
            assert_eq!(settled((dir_named, true), None, None), Ok(None));
            // The folder's own server, at the address or at one nobody named.
            assert_eq!(settled((dir_named, true), Some(HERE), None), mine);
            assert_eq!(
                settled((dir_named, false), Some(THERE), Some("/theirs")),
                mine
            );
            assert_eq!(settled((dir_named, true), None, Some("/mine")), mine);
            // The folder's server is elsewhere, and nothing is at the address named.
            assert!(settled((dir_named, true), Some(THERE), None).is_err());
        }
        // No folder was named: the server at the address, with its own folder.
        assert_eq!(settled((false, false), None, Some("/theirs")), theirs);
        assert_eq!(settled((false, true), None, Some("/theirs")), theirs);
        assert_eq!(settled((false, true), Some(THERE), Some("/theirs")), theirs);
        // A folder was named, and the server at the address has another.
        for (at_named, holder) in [(false, None), (true, None), (true, Some(THERE))] {
            let said = settled((true, at_named), holder, Some("/theirs")).unwrap_err();
            assert!(said.contains("/theirs") && said.contains("/mine"), "{said}");
        }
    }
}
