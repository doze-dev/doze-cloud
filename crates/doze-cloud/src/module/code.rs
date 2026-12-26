//! A declared function's code: the folder doze.hcl names, packaged as a deployment package and kept in a bucket of the module's own
//! on the instance, where CloudFormation has Lambda read it, as `sam deploy` and the CDK do with their assets.
//!
//! The package's key holds its content's hash, so the template changes exactly when the code does: an edit is deployed by the next
//! converge, and code that did not change is not uploaded or deployed again. Packages the stack no longer names are deleted once it
//! has settled.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::spec::AwsSpec;
use super::template::code_dir;
use crate::client::Client;

/// The bucket the packages are in.
pub(crate) const BUCKET: &str = "doze-function-code";
/// Lambda's limit on a function's unzipped code, with its layers.
const MAX_BYTES: u64 = 262_144_000;
/// The most files a zip archive's directory counts.
const MAX_FILES: usize = 65_534;
/// What a folder holds that is no part of its code, and changes while the code does not.
const LEFT_OUT: [&str; 2] = [".git", ".DS_Store"];

/// A function's deployment package.
pub(crate) struct Package {
    pub(crate) key: String,
    zip: Vec<u8>,
}

/// One file of a folder: its path in the package, where it is, and its permissions.
struct Found {
    name: String,
    path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
fn mode_of(m: &std::fs::Metadata, _name: &str) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o777
}

/// Windows has no executable bit: the file a `provided` runtime starts is given it.
#[cfg(not(unix))]
fn mode_of(_m: &std::fs::Metadata, name: &str) -> u32 {
    if name == "bootstrap" { 0o755 } else { 0o644 }
}

/// Every file under `dir`, links followed as `zip -r` does; `above` are the real paths of the folders it is in, so a link back up is
/// not followed for ever.
fn walk(
    dir: &Path,
    prefix: &str,
    above: &mut Vec<PathBuf>,
    total: &mut u64,
    out: &mut Vec<Found>,
) -> Result<(), String> {
    let unread = |e: std::io::Error, p: &Path| format!("{}: {e}", p.display());
    let real = dir.canonicalize().map_err(|e| unread(e, dir))?;
    if above.contains(&real) {
        return Ok(());
    }
    above.push(real);
    for entry in std::fs::read_dir(dir).map_err(|e| unread(e, dir))? {
        let path = entry.map_err(|e| unread(e, dir))?.path();
        let base = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
            format!(
                "{}: a file name in a package must be Unicode",
                path.display()
            )
        })?;
        if LEFT_OUT.contains(&base) {
            continue;
        }
        let name = format!("{prefix}{base}");
        let meta = std::fs::metadata(&path).map_err(|e| unread(e, &path))?;
        if meta.is_dir() {
            walk(&path, &format!("{name}/"), above, total, out)?;
        } else if meta.is_file() {
            *total += meta.len();
            let mode = mode_of(&meta, &name);
            out.push(Found { name, path, mode });
        }
        if *total > MAX_BYTES || out.len() > MAX_FILES {
            return Err(format!(
                "more than Lambda takes: at most {MAX_BYTES} bytes, and {MAX_FILES} files"
            ));
        }
    }
    above.pop();
    Ok(())
}

/// The package of the code in `dir` for `function`. The same files give the same bytes, whenever and wherever they are packaged.
fn package(function: &str, dir: &Path) -> Result<Package, String> {
    let mut found = Vec::new();
    walk(dir, "", &mut Vec::new(), &mut 0, &mut found)?;
    found.sort_by(|a, b| a.name.cmp(&b.name));
    let mut read = Vec::with_capacity(found.len());
    for f in &found {
        let bytes = std::fs::read(&f.path).map_err(|e| format!("{}: {e}", f.path.display()))?;
        read.push(bytes);
    }
    let files: Vec<(&str, &[u8], u32)> = found
        .iter()
        .zip(&read)
        .map(|(f, bytes)| (f.name.as_str(), bytes.as_slice(), f.mode))
        .collect();
    let zip = aws_cloudformation::zip::stored(&files);
    let hash = aws_auth::key::sha256_hex(&zip);
    Ok(Package {
        key: format!("{function}/{hash}.zip"),
        zip,
    })
}

/// The packages of the declared functions, by function name.
///
/// # Errors
/// Which function's code could not be packaged, and why.
pub(crate) fn packages(s: &AwsSpec, dir: &str) -> Result<BTreeMap<String, Package>, String> {
    s.function
        .iter()
        .map(|f| {
            let from = code_dir(&f.code, dir);
            let p = package(&f.name, Path::new(&from))
                .map_err(|e| format!("the code of function {:?} in {from}: {e}", f.name))?;
            Ok((f.name.clone(), p))
        })
        .collect()
}

/// Each package's key, by function name: what the template names.
pub(crate) fn keys(packages: &BTreeMap<String, Package>) -> BTreeMap<String, String> {
    packages
        .iter()
        .map(|(name, p)| (name.clone(), p.key.clone()))
        .collect()
}

fn said(what: &str, status: u16, body: &[u8]) -> String {
    let said = String::from_utf8_lossy(body);
    format!("{what} answered {status}: {said}")
}

/// Puts the packages in the instance's bucket, made first when it is not there; those it has already are not sent again.
pub(crate) fn upload(s3: &Client, packages: &BTreeMap<String, Package>) -> Result<(), String> {
    if packages.is_empty() {
        return Ok(());
    }
    if s3.s3("HEAD", BUCKET, "", &[])?.status == 404 {
        let made = s3.s3("PUT", BUCKET, "", s3.location().as_bytes())?;
        if made.status != 200 {
            return Err(said("making the code's bucket", made.status, &made.body));
        }
    }
    for p in packages.values() {
        let path = format!("{BUCKET}/{}", p.key);
        if s3.s3("HEAD", &path, "", &[])?.status == 200 {
            continue;
        }
        let put = s3.s3("PUT", &path, "", &p.zip)?;
        if put.status != 200 {
            return Err(said("uploading a function's code", put.status, &put.body));
        }
    }
    Ok(())
}

/// Deletes the packages the settled stack does not name. A package left behind costs disk and nothing else, so a failure is not one
/// of the converge.
pub(crate) fn sweep(s3: &Client, packages: &BTreeMap<String, Package>) {
    if packages.is_empty() {
        return;
    }
    let Ok(listed) = s3.s3("GET", BUCKET, "list-type=2", &[]) else {
        return;
    };
    let Ok(doc) = aws_wire::rest::xmlin::parse(&listed.body) else {
        return;
    };
    for item in doc.children.iter().filter(|c| c.name == "Contents") {
        let Some(key) = item.children.iter().find(|c| c.name == "Key") else {
            continue;
        };
        if !packages.values().any(|p| p.key == key.text) {
            s3.s3("DELETE", &format!("{BUCKET}/{}", key.text), "", &[])
                .ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_changes_with_the_code_and_only_with_it() {
        let dir = std::env::temp_dir().join(format!("doze-cloud-code-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("app.py"), "x = 1").unwrap();
        std::fs::write(dir.join("lib/b.py"), "y = 2").unwrap();
        let key = || package("f", &dir).unwrap().key;
        let first = key();
        assert!(
            first.starts_with("f/") && first.ends_with(".zip"),
            "{first}"
        );
        // Written again as it was, and what is no code.
        std::fs::write(dir.join("app.py"), "x = 1").unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".git/HEAD"), "ref").unwrap();
        assert_eq!(key(), first);
        std::fs::write(dir.join("lib/b.py"), "y = 3").unwrap();
        assert_ne!(key(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let before = key();
            std::fs::set_permissions(dir.join("app.py"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            assert_ne!(key(), before, "a file made executable is a change");
            // A link back up is not followed for ever.
            symlink(&dir, dir.join("lib/up")).unwrap();
            key();
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
