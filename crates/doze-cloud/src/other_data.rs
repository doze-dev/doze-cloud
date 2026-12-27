//! What a start says when the data a person expects is not where it looks: in another Region of the same folder, or on a disk that is not
//! there. Without a word it would look as if the data were lost.

use std::path::{Component, Path, PathBuf};

use aws_core::regions::HOME;

/// The services whose data is one for every Region, kept with the home Region's.
const GLOBAL: &[&str] = &["iam", "sts"];

/// What to say when `data` holds data of other Regions and none of `region`, by the files that are there: no database is opened for it, which
/// could fail or take long. So it is said until a service has made its file for `region`, which it does when it is first asked there.
pub(crate) fn of_regions(data: &Path, region: &str) -> Option<String> {
    let mut found: Vec<(String, Vec<&'static str>)> = Vec::new();
    for svc in crate::services::ALL {
        if GLOBAL.contains(&svc.name) {
            continue;
        }
        let dir = data.join(crate::data::dir_name(svc.name));
        let mut held = Vec::new();
        if holds_files(&dir) {
            held.push(HOME.to_owned());
        }
        for e in std::fs::read_dir(dir.join("regions")).into_iter().flatten() {
            if let Ok(e) = e
                && holds_files(&e.path())
            {
                held.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        for r in held {
            match found.iter_mut().find(|(name, _)| *name == r) {
                Some((_, services)) => services.push(svc.title),
                None => found.push((r, vec![svc.title])),
            }
        }
    }
    if found.is_empty() || found.iter().any(|(r, _)| r == region) {
        return None;
    }
    found.sort();
    let held: Vec<String> = found
        .iter()
        .map(|(r, services)| format!("{r} ({})", services.join(", ")))
        .collect();
    let first = found.first().map_or(HOME, |(r, _)| r.as_str());
    Some(format!(
        "{} holds data of {} and none of {region}, the region of this start. Nothing is lost: --region {first} (region = \"{first}\" in doze.hcl) uses it",
        data.display(),
        held.join(", ")
    ))
}

/// Whether a database is directly in `dir`.
fn holds_files(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "redb"))
}

/// The disk `data` is on by its path, when that disk is not there. Making the folder would start with none of its data.
pub(crate) fn missing_disk(data: &Path) -> Option<PathBuf> {
    missing_on(data, disk_of(data, std::env::consts::OS, is_mount_point))
}

fn missing_on(data: &Path, disk: Option<PathBuf>) -> Option<PathBuf> {
    let disk = disk.filter(|disk| !disk.exists())?;
    // Nobody but a person makes a folder in `/mnt`, so one named there may be a plain folder: `not_mounted` warns of it. Elsewhere the
    // system makes the mount point when the disk comes.
    let by_hand = disk == data && disk.starts_with("/mnt");
    (!by_hand).then_some(disk)
}

/// What to say when `data` is about to be made in a mount point no disk is mounted at: a plain folder is allowed there, so this is no
/// refusal.
#[cfg(unix)]
pub(crate) fn not_mounted(data: &Path) -> Option<String> {
    not_mounted_on(data, disk_of(data, std::env::consts::OS, is_mount_point))
}

#[cfg(unix)]
fn not_mounted_on(data: &Path, disk: Option<PathBuf>) -> Option<String> {
    let disk = disk.filter(|_| !data.exists())?;
    // The folder may be the mount point itself, and not there.
    let absent = !disk.exists() || !is_mount_point(&disk);
    absent.then(|| {
        format!(
            "{} is made new, and no disk is mounted at {}: if your data is on that disk, stop, mount it and start again",
            data.display(),
            disk.display()
        )
    })
}

/// Whether a disk is mounted at `path`: it is on another one than the folder it is in.
#[cfg(unix)]
fn is_mount_point(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    path.parent()
        .and_then(device)
        .is_some_and(|above| device(path).is_some_and(|here| here != above))
}

#[cfg(not(unix))]
const fn is_mount_point(_: &Path) -> bool {
    false
}

/// The disk a path is on by its name, where the system mounts disks; none when what would hold the disks is one itself (`/media/usb`, `/mnt`).
fn disk_of(data: &Path, os: &str, mounted: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let parts: Vec<&str> = data
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => p.to_str(),
            _ => None,
        })
        .collect();
    // How many parts name the disk, where the system mounts what is plugged in.
    let depth = match parts.as_slice() {
        ["Volumes", _, ..] if os == "macos" => 2,
        ["mnt", _, ..] if os == "linux" => 2,
        ["media", _, _, ..] if os == "linux" => 3,
        ["run", "media", _, _, ..] if os == "linux" => 4,
        _ => return None,
    };
    let parts = parts.into_iter().take(depth);
    let disk: PathBuf = std::iter::once("/").chain(parts).collect();
    (!disk.parent().is_some_and(mounted)).then_some(disk)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Before: `--data-dir /mnt/usb` with the disk away started empty without a word, and so did `/media/ada/usb`.
    #[test]
    fn a_folder_where_disks_are_mounted_is_refused_or_warned_of() {
        for (os, data, refused, warned) in [
            ("linux", "/mnt/no-disk-of-doze", false, true),
            ("linux", "/mnt/no-disk-of-doze/data", true, true),
            ("linux", "/media/ada/no-disk-of-doze", true, true),
            ("linux", "/media/ada/no-disk-of-doze/data", true, true),
            ("linux", "/run/media/ada/no-disk-of-doze", true, true),
            ("linux", "/run/media/ada/no-disk-of-doze/data", true, true),
            ("macos", "/Volumes/no-disk-of-doze", true, true),
            ("macos", "/Volumes/no-disk-of-doze/data", true, true),
            ("linux", "/srv/no-folder-of-doze", false, false),
            // A disk mounted at `/media/usb` itself, not in a folder of a user's.
            ("linux", "/media/usb/no-folder-of-doze", false, false),
            ("linux", "/media/usb/no-folder-of-doze/data", false, false),
            ("linux", "/media/ada/usb", true, true),
            ("macos", "/mnt/no-disk-of-doze", false, false),
        ] {
            let data = Path::new(data);
            let disk = disk_of(data, os, |p| p == Path::new("/media/usb"));
            assert_eq!(
                missing_on(data, disk.clone()).is_some(),
                refused,
                "{os} {data:?}"
            );
            assert_eq!(
                not_mounted_on(data, disk).is_some(),
                warned,
                "{os} {data:?}"
            );
        }
    }
}
