//! The volumes of a task: what each `volumes` entry of its definition is on the engine, and what each container mounts of them.
//!
//! - `host.sourcePath` is that path of this machine, as ECS's agent mounts it (the engine makes a folder that is not there).
//! - A volume that says nothing, a Docker volume of the `task` scope and one configured at launch (an EBS volume ECS makes for
//!   the task) are the task's own: its containers share it, and it goes with the task.
//! - A Docker volume of the `shared` scope is kept for the cluster's next tasks. So is a file system (EFS, FSx), for every task
//!   that names it: here it is a volume of the engine, empty at first, one for each root directory asked for.
//!
//! `volumesFrom` mounts what the other container's `mountPoints` mount; a volume only its image declares is not shared.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// What a volume of a definition is on the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Volume {
    /// A path of this machine.
    Path(String),
    /// A volume of the engine by its name; `keep`: past the task.
    Named { name: String, keep: bool },
}

fn text<'a>(v: &'a Value, at: &str) -> Option<&'a str> {
    v.pointer(at)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn list(v: Option<&Value>) -> impl Iterator<Item = &Value> {
    v.and_then(Value::as_array).into_iter().flatten()
}

/// The volumes of `def` by the name its containers use: a task's own begin with `task` (`doze-ecs-<task>`), a cluster's shared
/// ones with `cluster` (`doze-ecs-<scope>-<cluster>`), a file system's with `server` (`doze-ecs-<scope>`).
pub(crate) fn of(
    def: &Map<String, Value>,
    task: &str,
    cluster: &str,
    server: &str,
) -> BTreeMap<String, Volume> {
    list(def.get("volumes"))
        .filter_map(|v| {
            let name = text(v, "/name")?;
            let volume = if let Some(path) = text(v, "/host/sourcePath") {
                Volume::Path(path.to_owned())
            } else if let Some(system) = file_system(v) {
                Volume::Named {
                    name: format!("{server}-{system}"),
                    keep: true,
                }
            } else {
                let keep = text(v, "/dockerVolumeConfiguration/scope") == Some("shared");
                let of = if keep { cluster } else { task };
                Volume::Named {
                    name: format!("{of}-{name}"),
                    keep,
                }
            };
            Some((name.to_owned(), volume))
        })
        .collect()
}

/// A file system's name: its id, and the root directory mounted of it.
fn file_system(v: &Value) -> Option<String> {
    let (id, root) = [
        "/efsVolumeConfiguration",
        "/fsxWindowsFileServerVolumeConfiguration",
    ]
    .iter()
    .find_map(|at| {
        Some((
            text(v, &format!("{at}/fileSystemId"))?,
            text(v, &format!("{at}/rootDirectory")).unwrap_or_default(),
        ))
    })?;
    // A volume's name takes letters, digits, dots, hyphens and underscores.
    let root = root.trim_matches(['/', '\\']);
    let root: String = root
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    Some(if root.is_empty() {
        id.to_owned()
    } else {
        format!("{id}-{root}")
    })
}

/// What `container` mounts, as the engine takes it (`<path or volume>:<path inside>[:ro]`): its own mount points, then those of
/// the containers it takes volumes from, where it has none of its own at that path.
pub(crate) fn binds(
    container: &Value,
    def: &Map<String, Value>,
    volumes: &BTreeMap<String, Volume>,
) -> Vec<String> {
    let mut at = BTreeMap::new();
    mounts(container, volumes, false, &mut at);
    for from in list(container.get("volumesFrom")) {
        let read_only = from.get("readOnly").and_then(Value::as_bool) == Some(true);
        let source = list(def.get("containerDefinitions")).find(|c| {
            text(c, "/name").is_some() && text(c, "/name") == text(from, "/sourceContainer")
        });
        if let Some(c) = source {
            mounts(c, volumes, read_only, &mut at);
        }
    }
    at.into_iter()
        .map(|(inside, (what, read_only))| {
            let ro = if read_only { ":ro" } else { "" };
            format!("{what}:{inside}{ro}")
        })
        .collect()
}

fn mounts<'a>(
    c: &'a Value,
    volumes: &'a BTreeMap<String, Volume>,
    read_only: bool,
    at: &mut BTreeMap<&'a str, (&'a str, bool)>,
) {
    for m in list(c.get("mountPoints")) {
        let (Some(inside), Some(volume)) = (
            text(m, "/containerPath"),
            text(m, "/sourceVolume").and_then(|n| volumes.get(n)),
        ) else {
            continue;
        };
        let what = match volume {
            Volume::Path(p) => p,
            Volume::Named { name, .. } => name,
        };
        let ro = read_only || m.get("readOnly").and_then(Value::as_bool) == Some(true);
        at.entry(inside).or_insert((what, ro));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_kind_of_volume_is_a_path_the_tasks_own_or_kept() {
        let def = json!({"volumes": [
            {"name": "src", "host": {"sourcePath": "/work/site"}},
            {"name": "scratch", "host": {}},
            {"name": "tmp", "dockerVolumeConfiguration": {"scope": "task"}},
            {"name": "cache", "dockerVolumeConfiguration": {"scope": "shared", "autoprovision": true}},
            {"name": "files", "efsVolumeConfiguration": {"fileSystemId": "fs-1"}},
            {"name": "photos", "efsVolumeConfiguration": {"fileSystemId": "fs-1", "rootDirectory": "/shop/photos"}},
            {"name": "disk", "configuredAtLaunch": true},
        ]});
        let got = of(def.as_object().unwrap(), "t", "s-c", "s");
        let named = |name: &str, keep| Volume::Named {
            name: name.into(),
            keep,
        };
        for (name, want) in [
            ("src", Volume::Path("/work/site".into())),
            ("scratch", named("t-scratch", false)),
            ("tmp", named("t-tmp", false)),
            ("cache", named("s-c-cache", true)),
            ("files", named("s-fs-1", true)),
            ("photos", named("s-fs-1-shop_photos", true)),
            ("disk", named("t-disk", false)),
        ] {
            assert_eq!(got.get(name), Some(&want), "{name}");
        }
    }

    #[test]
    fn a_container_mounts_its_own_points_and_those_it_takes_from_another() {
        let def = json!({
            "volumes": [{"name": "src", "host": {"sourcePath": "/work"}}, {"name": "data"}],
            "containerDefinitions": [
                {"name": "web", "mountPoints": [
                    {"sourceVolume": "src", "containerPath": "/app", "readOnly": true},
                    {"sourceVolume": "data", "containerPath": "/data"}]},
                {"name": "side", "mountPoints": [{"sourceVolume": "data", "containerPath": "/app"}],
                 "volumesFrom": [{"sourceContainer": "web", "readOnly": true}]},
                {"name": "bare"},
            ],
        });
        let def = def.as_object().unwrap();
        let volumes = of(def, "t", "c", "s");
        let binds = |i: usize| binds(&def["containerDefinitions"][i], def, &volumes);
        assert_eq!(binds(0), ["/work:/app:ro", "t-data:/data"]);
        assert_eq!(binds(1), ["t-data:/app", "t-data:/data:ro"]);
        assert!(binds(2).is_empty());
    }
}
