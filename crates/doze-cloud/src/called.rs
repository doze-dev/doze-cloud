//! What a person types to run this program's AWS commands again: `doze-cloud aws ...`, by its name when it is on their `PATH`, else the path they started it by, or
//! its whole path where the command is for another terminal. Somebody who unpacked a download and typed `./doze-cloud` is told
//! to run its `env` in another terminal, which opens in another folder: neither `doze-cloud` nor `./doze-cloud` is found there.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const NAME: &str = "doze-cloud";
/// The cloud these commands are of, which comes before each.
pub(crate) const CLOUD: &str = "aws";

/// Where a command is to be typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Where {
    /// In the terminal this program was started from.
    Here,
    /// In another one, in whatever folder that is.
    Elsewhere,
}

/// This program and its arguments, as a command to type in this terminal.
pub(crate) fn command(args: &str) -> String {
    command_in(Where::Here, args)
}

/// This program and its arguments, as a command to type.
pub(crate) fn command_in(place: Where, args: &str) -> String {
    let path = away(place).map_or_else(|| NAME.to_owned(), |p| quote(&p));
    format!("{path} {CLOUD} {args}").trim_end().to_owned()
}

/// `verb` with the address it must be given to find the server at `endpoint`: none for the address every command tries by itself.
/// Another terminal is in another folder, where neither the data directory nor a doze-cloud-aws.toml says it.
pub(crate) fn about(verb: &str, endpoint: &str) -> String {
    let usual = crate::keys::find("listen").map_or("", |k| k.default);
    match endpoint
        .strip_prefix("http://")
        .map(|at| at.replace("localhost:", "127.0.0.1:"))
        .filter(|at| at != usual && at.parse::<std::net::SocketAddr>().is_ok())
    {
        Some(at) => format!("{verb} --listen {at}"),
        None => verb.to_owned(),
    }
}

/// The program's path, when its name alone would not find it.
fn away(place: Where) -> Option<String> {
    let typed = PathBuf::from(std::env::args_os().next()?);
    let cwd = std::env::current_dir().ok()?;
    let whole = path_to_type(&typed, &cwd, std::env::var_os("PATH").as_deref())?;
    match place {
        Where::Here => typed.to_str().map(str::to_owned),
        Where::Elsewhere => Some(whole),
    }
}

/// `typed` is how it was started. `None` for the bare name, for a folder that is on `path`, and for a program of another name:
/// doze starts this one as `aws-plugin`, whose path is no command for a person.
fn path_to_type(typed: &Path, cwd: &Path, path: Option<&OsStr>) -> Option<String> {
    if typed.file_stem()? != NAME {
        return None;
    }
    let folder = typed.parent().filter(|p| !p.as_os_str().is_empty())?;
    let folder: PathBuf = cwd
        .join(folder)
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect();
    let found = path.is_some_and(|p| std::env::split_paths(p).any(|dir| dir == folder));
    (!found).then(|| folder.join(typed.file_name()?).to_str().map(str::to_owned))?
}

/// A path as one word of a command (single quotes, where it has something a shell would read).
pub(crate) fn quote(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./:@+,~\\".contains(&b);
    if path.bytes().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn said(typed: &str, path: &str) -> Option<String> {
        path_to_type(
            Path::new(typed),
            Path::new("/home/ann/doze-cloud"),
            Some(OsStr::new(path)),
        )
    }

    #[test]
    fn a_program_off_the_path_is_named_by_its_whole_path() {
        assert_eq!(
            said("./doze-cloud", "/usr/bin").as_deref(),
            Some("/home/ann/doze-cloud/doze-cloud")
        );
        assert_eq!(
            said("/opt/x/doze-cloud", "/usr/bin").as_deref(),
            Some("/opt/x/doze-cloud")
        );
    }

    #[test]
    fn its_name_is_enough_when_the_shell_finds_it() {
        assert_eq!(said("doze-cloud", "/usr/bin"), None);
        assert_eq!(
            said("/usr/local/bin/doze-cloud", "/usr/bin:/usr/local/bin"),
            None
        );
    }

    #[test]
    fn a_server_on_another_port_is_named_by_its_address() {
        assert_eq!(about("env", "http://127.0.0.1:4566"), "env");
        assert_eq!(
            about("env", "http://127.0.0.1:4666"),
            "env --listen 127.0.0.1:4666"
        );
        assert_eq!(about("env", "http://localhost:4566"), "env");
        assert_eq!(
            about("env", "http://localhost:4666"),
            "env --listen 127.0.0.1:4666"
        );
        assert_eq!(about("env", "http://aws.shop.doze:4566"), "env");
    }

    #[test]
    fn every_command_names_the_cloud() {
        // The test program has another name, so this one is said by its own.
        assert_eq!(command(""), "doze-cloud aws");
        assert_eq!(command("env"), "doze-cloud aws env");
    }

    #[test]
    fn dozes_own_name_for_it_is_not_a_command() {
        assert_eq!(said("/home/ann/.doze/modules/aws-plugin", "/usr/bin"), None);
    }

    #[test]
    fn a_folder_with_a_space_is_one_word() {
        assert_eq!(quote("/a b/doze-cloud"), "'/a b/doze-cloud'");
        assert_eq!(quote("/a/doze-cloud"), "/a/doze-cloud");
    }
}
