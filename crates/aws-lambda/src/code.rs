//! Getting a function's (or a layer's) code in, as AWS takes it: an inline archive, an object in the local S3 (read over the peer bus
//! as the caller), or an image URI (stored, never run). An archive is written whole as `code.zip` and unpacked beside it, in a directory named by a fresh id (`flushed` gets both to the
//! disk); the directory is never changed afterwards, so a published version can share it with `$LATEST`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aws_core::base64;
use aws_peers::{Need, Peers};
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Caller;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::errors::{invalid, not_found};
use crate::model::Code;
use crate::zipread::{self, MAX_UNPACKED, ZipError};

/// The most a zipped package may be (Lambda: 50 MB direct, up to the unzipped limit through S3).
const MAX_ZIPPED: usize = 262_144_000;

/// The unpacked tree of `code`, which a process runs from.
pub(crate) fn root(base: &Path, code: &Code) -> PathBuf {
    match &code.local {
        // A record from before 2026-11-15, when a directory could be named as code: it still runs from there.
        Some(path) => PathBuf::from(path),
        None => base.join("code").join(&code.id).join("root"),
    }
}

fn unzip_error(e: ZipError) -> ApiError {
    match e {
        ZipError::Malformed => invalid(
            "Could not unzip uploaded file. Please check your file, then try to upload again.",
        ),
        ZipError::TooBig => invalid(format!(
            "Unzipped size must be smaller than {MAX_UNPACKED} bytes"
        )),
        ZipError::Io => ApiError::internal("the package could not be written"),
    }
}

/// Reads the `Code` (or a layer's `Content`) member into a stored [`Code`], writing and unpacking an archive.
///
/// # Errors
/// A package that is not a zip, is too big, names an object that is not there, or names no source.
pub(crate) async fn stage(
    base: &Path,
    peers: Option<&Peers>,
    caller: &Caller,
    spec: In<'_>,
) -> Result<Code, ApiError> {
    let text = |k: &str| spec.opt(k).filter(|s| !s.is_empty());
    if let Some(image) = text("ImageUri") {
        return Ok(Code {
            id: String::new(),
            local: None,
            sha256: String::new(),
            size: 0,
            image: Some(image.to_owned()),
        });
    }
    let package = if let Some(zip) = spec.bytes("ZipFile").filter(|z| !z.is_empty()) {
        // The gateway decoded the base64 when it read the request; the copy here is a memcpy.
        zip.to_vec()
    } else if let (Some(bucket), Some(key)) = (text("S3Bucket"), text("S3Key")) {
        fetch(peers, caller, bucket, key, text("S3ObjectVersion")).await?
    } else {
        return Err(invalid(
            "Please provide a source for function code. Zip file, S3 bucket and key, or an image URI.",
        ));
    };
    unpack(base, package).await
}

/// Decodes, hashes, unpacks and writes the archive, all on one blocking thread: a 250 MB package is seconds of work.
async fn unpack(base: &Path, bytes: Vec<u8>) -> Result<Code, ApiError> {
    let id = aws_seal::random::uuid_v4()?;
    let dir = base.join("code").join(&id);
    let (sha256, size) = doze_runtime::heavy(move || {
        if bytes.len() > MAX_ZIPPED {
            return Err(invalid("Zipped size must be smaller than 262144000 bytes"));
        }
        let sha256 = base64::encode(&Sha256::digest(&bytes));
        let made = crate::flushed::begin(&dir, &bytes)
            .map_err(|_| ZipError::Io)
            .and_then(|()| zipread::extract(&bytes, &dir.join("root")));
        if let Err(e) = made {
            crate::flushed::abandon(&dir);
            return Err(unzip_error(e));
        }
        Ok((sha256, bytes.len() as u64))
    })
    .await
    .map_err(|_| ApiError::internal("unpacking was interrupted"))??;
    crate::flushed::finish_later(base.join("code").join(&id));
    Ok(Code {
        id,
        local: None,
        sha256,
        size,
        image: None,
    })
}

/// The object from the local S3, read as the caller (their `s3:GetObject` is asked for first).
async fn fetch(
    peers: Option<&Peers>,
    caller: &Caller,
    bucket: &str,
    key: &str,
    version: Option<&str>,
) -> Result<Vec<u8>, ApiError> {
    let peers =
        peers.ok_or_else(|| invalid("S3 is not running, so the code cannot be read from it."))?;
    peers
        .authorize(
            caller,
            vec![Need::new(
                "s3:GetObject",
                format!("arn:aws:s3:::{bucket}/{key}"),
            )],
        )
        .await?;
    let mut body = json!({"Bucket": bucket, "Key": key});
    if let Some(v) = version {
        crate::set(&mut body, "VersionId", json!(v));
    }
    let mut reply = peers
        .call_rest("lambda", caller, "s3", "GetObject", &body)
        .await
        .map_err(|e| {
            if e.status == 404 {
                invalid(format!(
                    "Error occurred while GetObject. S3 Error Code: {}. S3 Error Message: {}",
                    e.code, e.message
                ))
            } else {
                e
            }
        })?;
    let Some(mut stream) = reply.body.take() else {
        return Err(not_found("The object has no body."));
    };
    let mut out = Vec::new();
    while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        let chunk = chunk.map_err(|e| ApiError::internal(format!("reading the object: {e}")))?;
        out.extend_from_slice(&chunk);
        if out.len() > MAX_ZIPPED {
            return Err(invalid("Zipped size must be smaller than 262144000 bytes"));
        }
    }
    Ok(out)
}

/// Where code nothing refers to waits to be deleted: beside `code/`, so nothing that reads `code/` sees it.
const TRASH: &str = "code-trash";

/// Removes the directories of `code/` that none of `keep` names. Called from the actor once a change that drops a reference is on disk: each
/// is renamed into `code-trash/` here (one rename, whatever its size), and the trash is emptied by one job on a blocking thread
/// (a Node package's tree can take a second to delete). A tree changed within `grace` is left for a later sweep: an operation
/// unpacks its code before the actor is asked to keep it (a `CreateFunction` under way while another call drops a reference).
pub(crate) fn sweep(base: &Path, keep: &std::collections::BTreeSet<String>, grace: Duration) {
    let Ok(read) = std::fs::read_dir(base.join("code")) else {
        return;
    };
    let trash = base.join(TRASH);
    let now = std::time::SystemTime::now();
    let settled = |e: &std::fs::DirEntry| {
        e.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| now.duration_since(at).unwrap_or_default() >= grace)
    };
    for entry in read.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name) && settled(&entry) && std::fs::create_dir_all(&trash).is_ok() {
            // WHY: a tree that cannot be moved stays where it is, and the next sweep tries again.
            drop(std::fs::rename(entry.path(), trash.join(&name)));
        }
    }
    if std::fs::read_dir(&trash).is_ok_and(|mut d| d.next().is_some()) {
        empty_later(trash);
    }
}

/// At a region's start, before the trash is emptied: code in the trash that one of `ids` (the records' own) names is moved back.
/// A sweep moves only what no saved record names; this is for a file put back from a copy, and for what an earlier version moved
/// before the change that dropped it was saved.
pub(crate) fn bring_back(base: &Path, ids: &std::collections::BTreeSet<String>) {
    let (code, trash) = (base.join("code"), base.join(TRASH));
    if !trash.is_dir() {
        return;
    }
    for id in ids.iter().filter(|id| !id.is_empty()) {
        let (from, to) = (trash.join(id), code.join(id));
        if from.is_dir() && !to.exists() {
            // WHY: a tree that cannot be moved is left, and emptied: its function says that its code is missing.
            drop(std::fs::create_dir_all(&code));
            drop(std::fs::rename(&from, &to));
        }
    }
}

/// At a region's start (its open, already on a blocking thread): what an earlier run left in the trash is emptied by a job of its
/// own, so the open does not wait for it and a run that never drops code again does not keep it.
pub(crate) fn empty_left_trash(base: &Path) {
    let trash = base.join(TRASH);
    if std::fs::read_dir(&trash).is_ok_and(|mut d| d.next().is_some()) {
        empty_later(trash);
    }
}

/// Empties the trash on a blocking thread (inline when there is no runtime: a test).
fn empty_later(trash: PathBuf) {
    let empty = move || {
        for entry in std::fs::read_dir(&trash).into_iter().flatten().flatten() {
            // WHY: a job that runs beside another finds some trees gone already; what is left is emptied by the next sweep.
            drop(std::fs::remove_dir_all(entry.path()));
        }
    };
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn(doze_runtime::heavy(empty))),
        Err(_) => empty(),
    }
}

impl crate::Inner {
    /// What an operation needs read before its state is touched: the code it brings, and the role it names.
    pub(crate) async fn stage(
        &self,
        op: aws_model_lambda::Operation,
        r: &In<'_>,
    ) -> Result<crate::core::Staged, ApiError> {
        use aws_model_lambda::Operation;
        let mut staged = crate::core::Staged::default();
        let base = self.region_dir(r.region());
        let spec = match op {
            Operation::CreateFunction => r.get("Code"),
            Operation::PublishLayerVersion => r.get("Content"),
            Operation::UpdateFunctionCode if r.flag("DryRun") != Some(true) => Some(*r),
            _ => None,
        };
        if let Some(spec) = spec {
            staged.code = Some(stage(&base, self.peers.as_deref(), r.caller(), spec).await?);
        }
        if matches!(
            op,
            Operation::CreateFunction | Operation::UpdateFunctionConfiguration
        ) && let Some(role) = r.opt("Role")
        {
            staged.role = crate::role::check(self.peers.as_deref(), r.caller(), role).await;
        }
        Ok(staged)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[tokio::test]
    async fn a_swept_tree_leaves_code_at_once_and_is_deleted_off_the_actor() {
        let base = std::env::temp_dir().join(format!("doze-lambda-sweep-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&base));
        for tree in [
            "code/kept/root",
            "code/dropped/root/node_modules/a",
            "code-trash/left-by-an-earlier-run",
        ] {
            std::fs::create_dir_all(base.join(tree)).unwrap();
        }
        for n in 0..200 {
            std::fs::write(
                base.join(format!("code/dropped/root/node_modules/a/{n}.js")),
                b"x",
            )
            .unwrap();
        }
        sweep(
            &base,
            &std::collections::BTreeSet::from(["kept".to_owned()]),
            Duration::ZERO,
        );
        assert!(base.join("code/kept").is_dir());
        assert!(
            !base.join("code/dropped").exists(),
            "moved out of code/ before the sweep returns"
        );
        let trash = base.join(TRASH);
        for _ in 0..500 {
            if std::fs::read_dir(&trash).unwrap().next().is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            std::fs::read_dir(&trash).unwrap().count(),
            0,
            "the trash is emptied, an earlier run's too"
        );
        drop(std::fs::remove_dir_all(&base));
    }

    /// Before: a tree a `CreateFunction` had just unpacked, not yet kept by the actor, was swept by a delete running beside it.
    #[test]
    fn a_tree_just_unpacked_is_left_by_a_sweep_until_its_grace_has_passed() {
        let base =
            std::env::temp_dir().join(format!("doze-lambda-sweep-grace-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&base));
        std::fs::create_dir_all(base.join("code/unpacking/root")).unwrap();
        let keep = std::collections::BTreeSet::new();
        sweep(&base, &keep, Duration::from_secs(60));
        assert!(
            base.join("code/unpacking/root").is_dir(),
            "left: it may be about to be kept"
        );
        sweep(&base, &keep, Duration::ZERO);
        assert!(!base.join("code/unpacking").exists(), "swept once settled");
        drop(std::fs::remove_dir_all(&base));
    }

    /// Before: what an earlier run left in `code-trash/` stayed until the first sweep of this run, which might never come.
    #[test]
    fn what_an_earlier_run_left_in_the_trash_is_emptied_at_start() {
        let base =
            std::env::temp_dir().join(format!("doze-lambda-left-trash-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&base));
        std::fs::create_dir_all(base.join("code-trash/left/root")).unwrap();
        empty_left_trash(&base);
        assert_eq!(std::fs::read_dir(base.join(TRASH)).unwrap().count(), 0);
        drop(std::fs::remove_dir_all(&base));
    }
}
