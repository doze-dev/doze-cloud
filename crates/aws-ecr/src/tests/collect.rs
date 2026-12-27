//! A collection keeps every image ECR lists, tagged or not, and is not made when it cannot be sure of that.

use super::World;

/// The registry's own file for a manifest it holds.
fn link(w: &World, repo: &str, digest: &str) -> std::path::PathBuf {
    let repo = doze_oci::Digest::of(repo.as_bytes()).hex().to_owned();
    let store = w.dir.path().join("ecr/registry/us-east-1");
    let account = std::fs::read_dir(&store)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    account
        .join("repos")
        .join(repo)
        .join("manifests")
        .join(digest.replacen(':', ".", 1))
}

#[tokio::test]
async fn an_untagged_image_outlives_a_collection_that_could_not_make_it_young() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, old) = w.push(&auth, "app", "latest", "one").await;
    w.push(&auth, "app", "latest", "two").await;
    w.days(2);
    // The registry cannot write the file it renews the image in (a full disk does this): its temporary name is taken
    // by a file that cannot be written.
    let file = link(&w, "app", &old);
    let taken = file.with_file_name(format!(
        "{}.tmp",
        file.file_name().unwrap().to_str().unwrap()
    ));
    std::fs::write(&taken, b"").unwrap();
    let mut mode = std::fs::metadata(&taken).unwrap().permissions();
    mode.set_readonly(true);
    std::fs::set_permissions(&taken, mode).unwrap();
    assert_eq!(w.ecr.collect("us-east-1").await, 0);
    drop(std::fs::remove_file(&taken));
    let auth = w.login().await;
    let target = format!("app/manifests/{old}");
    let got = w.v2("GET", &target, Some(&auth), &[], b"").await;
    assert_eq!(got.status, 200, "the image is still there");
    // Once it can be written the collection is made, and keeps it all the same.
    w.ecr.collect("us-east-1").await;
    let got = w.v2("GET", &target, Some(&auth), &[], b"").await;
    assert_eq!(got.status, 200);
}

/// The files under every `<account>/<below>` of `dir`.
fn files(dir: &std::path::Path, below: &str) -> usize {
    fn count(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| match e.file_type().unwrap().is_dir() {
                true => count(&e.path()),
                false => 1,
            })
            .sum()
    }
    std::fs::read_dir(dir)
        .unwrap()
        .map(|a| count(&a.unwrap().path().join(below)))
        .sum()
}

#[tokio::test]
async fn what_ecr_deleted_is_collected() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, digest) = w.push(&auth, "app", "latest", "one").await;
    w.push(&auth, "app", "kept", "two").await;
    w.ok(
        "BatchDeleteImage",
        serde_json::json!({"repositoryName": "app", "imageIds": [{"imageDigest": digest}]}),
    )
    .await;
    w.days(2);
    w.ecr.collect("us-east-1").await;
    let left = files(&w.dir.path().join("ecr/registry/us-east-1"), "blobs");
    assert_eq!(left, 3, "the manifest, config and layer of `kept`");
}
