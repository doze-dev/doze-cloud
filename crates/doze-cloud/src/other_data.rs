//! What a start says when the data a person expects is not where it looks: in another Region of the same folder, or on a disk that is not
//! there. Without a word it would look as if the data were lost.

use std::path::{Component, Path, PathBuf};

use aws_core::regions::HOME;
use redb::{ReadableDatabase as _, ReadableTableMetadata as _};

/// The services whose data is one for every Region, kept with the home Region's.
const GLOBAL: &[&str] = &["iam", "sts"];

/// What a service has in a Region as soon as it is asked there: the default event bus, the default schedule group, KMS's sealing
/// key. One row of these tables is nothing.
const DEFAULTS: &[&str] = &["buses", "groups", "meta"];

/// What to say when `data` holds data of other Regions and none of `region`. Files alone are no data: a service makes them when it is
/// first asked in a Region, which a start, a listing or the console does.
pub(crate) fn of_regions(data: &Path, region: &str) -> Option<String> {
    let kept = || {
        let all = crate::services::ALL.iter();
        all.filter(|svc| !GLOBAL.contains(&svc.name))
            .map(|svc| (svc.title, data.join(crate::data::dir_name(svc.name))))
    };
    // This Region first: once something is there, which is the usual start, nothing more is opened.
    if kept().any(|(_, dir)| holds_data(&files_of(&dir, region))) {
        return None;
    }
    let mut found: Vec<(String, Vec<&'static str>)> = Vec::new();
    for (title, dir) in kept() {
        for r in regions_in(&dir) {
            if r == region || !holds_data(&files_of(&dir, &r)) {
                continue;
            }
            match found.iter_mut().find(|(name, _)| *name == r) {
                Some((_, services)) => services.push(title),
                None => found.push((r, vec![title])),
            }
        }
    }
    found.sort();
    let held: Vec<String> = found
        .iter()
        .map(|(r, services)| format!("{r} ({})", services.join(", ")))
        .collect();
    let (first, _) = found.first()?;
    Some(format!(
        "{} holds data of {} and none of {region}, the region of this start. Nothing is lost: --region {first} (region = \"{first}\" in doze.hcl) uses it",
        data.display(),
        held.join(", ")
    ))
}

/// Where a service whose folder is `dir` keeps a Region's files.
fn files_of(dir: &Path, region: &str) -> PathBuf {
    if region == HOME {
        dir.to_path_buf()
    } else {
        dir.join("regions").join(region)
    }
}

/// The Regions a service may have files of.
fn regions_in(dir: &Path) -> Vec<String> {
    let others = std::fs::read_dir(dir.join("regions"));
    let others = others.into_iter().flatten().flatten();
    std::iter::once(HOME.to_owned())
        .chain(others.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// Whether a database directly in `dir` holds anything.
fn holds_data(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "redb"))
        // One that cannot be read is no empty one; its service says what is wrong with it.
        .any(|p| holds_rows(&p).unwrap_or(true))
}

fn holds_rows(file: &Path) -> Result<bool, redb::Error> {
    match redb::ReadOnlyDatabase::open(file) {
        Ok(db) => any_row(&db.begin_read()?),
        // A kill left it open: it is repaired here as its service would do it a moment later.
        Err(redb::DatabaseError::RepairAborted) => {
            let db = redb::Database::open(file)?;
            any_row(&db.begin_read()?)
        }
        Err(e) => Err(e.into()),
    }
}

fn any_row(read: &redb::ReadTransaction) -> Result<bool, redb::Error> {
    for table in read.list_tables()? {
        let nothing = u64::from(DEFAULTS.contains(&redb::TableHandle::name(&table)));
        if read.open_untyped_table(table)?.len()? > nothing {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The disk `data` is on by its path, when that disk is not there. Making the folder would start with none of its data. A path that names
/// the disk itself may as well be a plain folder to be made (`/mnt/data`): it says nothing.
pub(crate) fn missing_disk(data: &Path) -> Option<PathBuf> {
    disk_of(data).filter(|disk| disk != data && !disk.exists())
}

/// What to say when `data` is about to be made in a mount point no disk is mounted at: a plain folder is allowed there, so this is no
/// refusal.
#[cfg(unix)]
pub(crate) fn not_mounted(data: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let disk = disk_of(data).filter(|_| !data.exists())?;
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    (device(&disk)? == device(disk.parent()?)?).then(|| {
        format!(
            "{} is made new, and no disk is mounted at {}: if your data is on that disk, stop, mount it and start again",
            data.display(),
            disk.display()
        )
    })
}

/// The disk a path is on by its name, where the system mounts disks.
fn disk_of(data: &Path) -> Option<PathBuf> {
    let parts: Vec<&str> = data
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => p.to_str(),
            _ => None,
        })
        .collect();
    // How many parts name the disk, where the system mounts what is plugged in.
    let depth = match parts.as_slice() {
        ["Volumes", _, ..] if cfg!(target_os = "macos") => 2,
        ["mnt", _, ..] if cfg!(target_os = "linux") => 2,
        ["media", _, _, ..] if cfg!(target_os = "linux") => 3,
        ["run", "media", _, _, ..] if cfg!(target_os = "linux") => 4,
        _ => return None,
    };
    let parts = parts.into_iter().take(depth);
    Some(std::iter::once("/").chain(parts).collect())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    /// Before: `--data-dir /mnt/data` was refused until somebody had made the folder.
    #[test]
    fn a_folder_where_disks_are_mounted_may_be_made() {
        let disk = if cfg!(target_os = "macos") {
            Path::new("/Volumes/no-such-disk-of-doze")
        } else {
            Path::new("/mnt/no-such-disk-of-doze")
        };
        assert_eq!(missing_disk(disk), None);
        assert_eq!(missing_disk(&disk.join("data")).as_deref(), Some(disk));
    }
}
