//! The CDK's `BucketDeployment`, done natively: its sources unpacked into the bucket, filtered as `aws s3 sync` filters, and pruned.

use serde_json::{Value, json};

use super::World;

async fn put(w: &World, bucket: &str, key: &str, body: Vec<u8>) {
    w.peers
        .call_rest_with_body(
            "test",
            &w.caller,
            ("s3", "PutObject"),
            &json!({"Bucket": bucket, "Key": key}),
            bytes::Bytes::from(body),
        )
        .await
        .unwrap();
}

async fn keys(w: &World, bucket: &str) -> Vec<String> {
    let listed = w
        .peers
        .call_rest(
            "test",
            &w.caller,
            "s3",
            "ListObjectsV2",
            &json!({"Bucket": bucket}),
        )
        .await
        .unwrap()
        .json;
    listed["Contents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| o["Key"].as_str().unwrap().to_owned())
        .collect()
}

fn deployment(filters: Value) -> Value {
    let mut p = json!({"ServiceToken": "arn:aws:lambda:us-east-1:111122223333:function:x",
        "SourceBucketNames": ["assets"], "SourceObjectKeys": ["site.zip"],
        "DestinationBucketName": "site", "DestinationBucketKeyPrefix": "web/"});
    if let (Some(p), Some(f)) = (p.as_object_mut(), filters.as_object()) {
        p.extend(f.clone());
    }
    json!({"Resources": {"D": {"Type": "Custom::CDKBucketDeploymentABC", "Properties": p}}})
}

#[tokio::test]
async fn filters_choose_the_files_and_pruning_spares_what_they_leave_out() {
    let w = World::new();
    for b in ["assets", "site"] {
        w.peers
            .call_rest(
                "test",
                &w.caller,
                "s3",
                "CreateBucket",
                &json!({"Bucket": b}),
            )
            .await
            .unwrap();
    }
    let zip = crate::zip::stored(&[
        ("index.html", b"<p>hi</p>", 0o644),
        ("app.js", b"1", 0o644),
        ("app.js.map", b"{}", 0o644),
        ("docs/guide.html", b"g", 0o644),
        ("notes.md", b"n", 0o644),
    ]);
    put(&w, "assets", "site.zip", zip).await;
    // Kept by the filters (left out of the sync, so never pruned) and stale (in the sync, not in the sources).
    put(&w, "site", "web/local.md", b"mine".to_vec()).await;
    put(&w, "site", "web/old.html", b"stale".to_vec()).await;
    let t = deployment(json!({"Exclude": ["*"], "Include": ["*.html", "*.js"]}));
    assert_eq!(w.create("d1", t, &[]).await, "CREATE_COMPLETE");
    let mut got = keys(&w, "site").await;
    got.sort();
    assert_eq!(
        got,
        [
            "web/app.js",
            "web/docs/guide.html",
            "web/index.html",
            "web/local.md"
        ]
    );
    let t = deployment(json!({"Exclude": ["*.map", "docs/*"]}));
    assert_eq!(w.create("d2", t, &[]).await, "CREATE_COMPLETE");
    let mut got = keys(&w, "site").await;
    got.sort();
    assert_eq!(
        got,
        [
            "web/app.js",
            "web/docs/guide.html",
            "web/index.html",
            "web/notes.md"
        ]
    );
}
