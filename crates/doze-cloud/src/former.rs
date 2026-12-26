//! The names of before: through 0.3.16 this program was `doze-aws`, and its settings file, its data folder and its variables were
//! named for it. What somebody has under those names is still read and used, where it is, and one line says the name it has now.
//! Nothing is renamed or moved for them, and nothing is passed over without a word.

use std::path::{Path, PathBuf};

/// The settings file's name of before ([`crate::config::DEFAULT_FILE`] now).
pub(crate) const FILE: &str = "doze-aws.toml";
/// The data folder's name of before (the default of `data-dir` now is [`DATA_NOW`]).
pub(crate) const DATA: &str = "doze-aws-data";
/// The data folder a start without `--data-dir` keeps its data in.
pub(crate) const DATA_NOW: &str = "doze-cloud-aws-data";

const PREFIX: &str = "DOZE_AWS_";
const PREFIX_NOW: &str = crate::keys::ENV_PREFIX;

/// The former name of a variable (`DOZE_AWS_REGION` of `DOZE_CLOUD_AWS_REGION`).
fn former_variable(name: &str) -> String {
    format!("{PREFIX}{}", name.strip_prefix(PREFIX_NOW).unwrap_or(name))
}

/// The variable to read for `name`: `name` itself, or its former name when only that is set.
pub(crate) fn variable(name: &str) -> String {
    let before = former_variable(name);
    if std::env::var_os(name).is_none() && std::env::var_os(&before).is_some() {
        return before;
    }
    name.to_owned()
}

/// What to say of the former variables that are set, among `names` (the names of now).
pub(crate) fn variables_said(names: &[String], set: &dyn Fn(&str) -> bool) -> Vec<String> {
    names
        .iter()
        .map(|name| (name, former_variable(name)))
        .filter(|(_, before)| set(before))
        .map(|(name, before)| {
            if set(name) {
                format!("{before} is not read, as {name}, its name now, is set too")
            } else {
                format!("read {before}; its name is now {name}")
            }
        })
        .collect()
}

/// The settings file of `cwd`: the one named as now, else the one named as before; and what to say of the latter.
pub(crate) fn settings_file(cwd: &Path) -> (Option<PathBuf>, Option<String>) {
    let (now, before) = (cwd.join(crate::config::DEFAULT_FILE), cwd.join(FILE));
    let name = crate::config::DEFAULT_FILE;
    match (now.is_file(), before.is_file()) {
        (true, false) => (Some(now), None),
        (true, true) => (
            Some(now),
            Some(format!(
                "./{FILE} is not read, as ./{name}, its name now, is there too"
            )),
        ),
        (false, true) => (
            Some(before),
            Some(format!(
                "read ./{FILE}; its name is now {name} (rename it when you like)"
            )),
        ),
        (false, false) => (None, None),
    }
}

/// The data folder of a start in `cwd` that names none: the one named as before when only that is there; and what to say of it.
pub(crate) fn data_dir(cwd: &Path) -> (PathBuf, Option<String>) {
    let (now, before) = (cwd.join(DATA_NOW), cwd.join(DATA));
    match (now.exists(), before.is_dir()) {
        (false, true) => (
            before,
            Some(format!(
                "using the data in ./{DATA}; the folder's name is now {DATA_NOW} (rename it when doze-cloud is stopped, if you like)"
            )),
        ),
        (true, true) => (
            now,
            Some(format!(
                "the data in ./{DATA} is not used, as ./{DATA_NOW}, the folder's name now, is there too (--data-dir ./{DATA} uses it)"
            )),
        ),
        _ => (now, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_former_variable_is_named_with_its_new_name() {
        let names = [crate::keys::env_var("region")];
        let said = |set: &[&str]| variables_said(&names, &|n| set.contains(&n));
        assert_eq!(said(&["DOZE_CLOUD_AWS_REGION"]), [] as [String; 0]);
        assert_eq!(
            said(&["DOZE_AWS_REGION"]),
            ["read DOZE_AWS_REGION; its name is now DOZE_CLOUD_AWS_REGION"]
        );
        assert_eq!(
            said(&["DOZE_AWS_REGION", "DOZE_CLOUD_AWS_REGION"]),
            ["DOZE_AWS_REGION is not read, as DOZE_CLOUD_AWS_REGION, its name now, is set too"]
        );
    }

    #[test]
    fn the_former_file_is_read_unless_the_new_one_is_there() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(settings_file(dir.path()), (None, None));
        std::fs::write(dir.path().join(FILE), "").unwrap();
        let (file, said) = settings_file(dir.path());
        assert_eq!(file, Some(dir.path().join(FILE)));
        assert!(said.unwrap().contains("doze-cloud-aws.toml"));
        let now = dir.path().join(crate::config::DEFAULT_FILE);
        std::fs::write(&now, "").unwrap();
        let (file, said) = settings_file(dir.path());
        assert_eq!(file, Some(now));
        assert!(said.unwrap().contains("./doze-aws.toml is not read"));
    }

    #[test]
    fn the_former_folder_is_used_unless_the_new_one_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let (now, before) = (dir.path().join(DATA_NOW), dir.path().join(DATA));
        assert_eq!(data_dir(dir.path()), (now.clone(), None));
        std::fs::create_dir(&before).unwrap();
        let (used, said) = data_dir(dir.path());
        assert_eq!(used, before);
        assert!(said.unwrap().contains(DATA_NOW));
        std::fs::create_dir(&now).unwrap();
        let (used, said) = data_dir(dir.path());
        assert_eq!(used, now);
        assert!(said.unwrap().contains("./doze-aws-data is not used"));
    }
}
