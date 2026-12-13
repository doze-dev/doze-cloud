//! Object Lock over a real socket, with a clock the test moves: retention and legal holds block exactly the deletes AWS blocks; the
//! bucket's default retention, multipart uploads, lifecycle, and the policy status.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines
)]

mod support;
use support::lab::{BYPASS, DAY_MS, LATER, SOON, denied, lab};

#[tokio::test]
async fn retention_blocks_a_delete_that_names_the_version_and_governance_gives_way_to_bypass() {
    let lab = lab("retention").await;
    lab.lock_bucket("lkb").await;
    let id = lab.put("/lkb/a", &[]).await;
    assert!(!id.is_empty(), "an Object Lock bucket is versioned");

    // Nothing is retained yet.
    let none = lab.call("GET", "/lkb/a?retention", &[], "").await;
    assert_eq!(none.status, 404);
    assert!(none.text().contains("NoSuchObjectLockConfiguration"));

    let put = lab.retain("/lkb/a", &[], "GOVERNANCE", SOON).await;
    assert_eq!(put.status, 200, "{}", put.text());
    let got = lab.call("GET", "/lkb/a?retention", &[], "").await;
    assert_eq!(got.status, 200);
    assert!(
        got.text().contains("<Mode>GOVERNANCE</Mode>"),
        "{}",
        got.text()
    );
    assert!(
        got.text()
            .contains("<RetainUntilDate>2023-11-20T00:00:00.000Z</RetainUntilDate>"),
        "{}",
        got.text()
    );
    let head = lab.call("HEAD", "/lkb/a", &[], "").await;
    assert_eq!(head.header("x-amz-object-lock-mode"), Some("GOVERNANCE"));
    assert_eq!(
        head.header("x-amz-object-lock-retain-until-date"),
        Some("2023-11-20T00:00:00.000Z")
    );

    // A delete without a version only adds a marker; one that names the version is refused.
    let marker = lab.call("DELETE", "/lkb/a", &[], "").await;
    assert_eq!(marker.status, 204);
    assert_eq!(marker.header("x-amz-delete-marker"), Some("true"));
    let path = format!("/lkb/a?versionId={id}");
    let refused = lab.call("DELETE", &path, &[], "").await;
    assert!(denied(&refused), "{}", refused.text());
    assert!(
        refused
            .text()
            .contains("Access Denied because object protected by object lock.")
    );
    // The version is still there.
    assert_eq!(lab.call("GET", &path, &[], "").await.status, 200);

    // Shortening needs the bypass; extending does not.
    let shorter = lab
        .retain(&path, &[], "GOVERNANCE", "2023-11-17T00:00:00Z")
        .await;
    assert!(denied(&shorter), "{}", shorter.text());
    assert_eq!(
        lab.retain(&path, &[], "GOVERNANCE", LATER).await.status,
        200
    );
    assert_eq!(
        lab.retain(&path, &[BYPASS], "GOVERNANCE", "2023-11-17T00:00:00Z")
            .await
            .status,
        200
    );

    // With the bypass the version can go.
    assert_eq!(lab.call("DELETE", &path, &[BYPASS], "").await.status, 204);
    assert_eq!(lab.call("GET", &path, &[], "").await.status, 404);
    lab.stop().await;
}

#[tokio::test]
async fn compliance_cannot_be_bypassed_shortened_or_weakened_until_it_runs_out() {
    let lab = lab("compliance").await;
    lab.lock_bucket("clb").await;
    let id = lab.put("/clb/a", &[]).await;
    let path = format!("/clb/a?versionId={id}");
    assert_eq!(
        lab.retain("/clb/a", &[], "COMPLIANCE", SOON).await.status,
        200
    );

    assert!(denied(&lab.call("DELETE", &path, &[BYPASS], "").await));
    assert!(denied(
        &lab.retain("/clb/a", &[BYPASS], "COMPLIANCE", "2023-11-16T00:00:00Z")
            .await
    ));
    assert!(denied(
        &lab.retain("/clb/a", &[BYPASS], "GOVERNANCE", LATER).await
    ));
    // Extended, it still stands.
    assert_eq!(
        lab.retain("/clb/a", &[], "COMPLIANCE", LATER).await.status,
        200
    );

    // DeleteObjects reports the key it cannot delete and goes on with the rest.
    let free = lab.put("/clb/free", &[]).await;
    let body = format!(
        "<Delete><Object><Key>a</Key><VersionId>{id}</VersionId></Object><Object><Key>free</Key><VersionId>{free}</VersionId></Object></Delete>"
    );
    let batch = lab.call("POST", "/clb?delete", &[BYPASS], &body).await;
    assert_eq!(batch.status, 200, "{}", batch.text());
    let text = batch.text();
    assert!(
        text.contains("<Error><Key>a</Key>") && text.contains("<Code>AccessDenied</Code>"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "<Deleted><Key>free</Key><VersionId>{free}</VersionId>"
        )),
        "{text}"
    );

    // Nine days on it has run out (LATER is ten days from the start), and the version goes.
    lab.clock.advance(9 * DAY_MS);
    assert!(denied(&lab.call("DELETE", &path, &[], "").await));
    lab.clock.advance(2 * DAY_MS);
    assert_eq!(lab.call("DELETE", &path, &[], "").await.status, 204);
    lab.stop().await;
}

#[tokio::test]
async fn a_legal_hold_blocks_until_it_is_switched_off_and_is_not_bypassed() {
    let lab = lab("hold").await;
    lab.lock_bucket("lhb").await;
    let id = lab.put("/lhb/a", &[]).await;
    let path = format!("/lhb/a?versionId={id}");
    let unset = lab.call("GET", "/lhb/a?legal-hold", &[], "").await;
    assert_eq!(unset.status, 404);

    let on = lab
        .call(
            "PUT",
            "/lhb/a?legal-hold",
            &[],
            "<LegalHold><Status>ON</Status></LegalHold>",
        )
        .await;
    assert_eq!(on.status, 200, "{}", on.text());
    let got = lab.call("GET", "/lhb/a?legal-hold", &[], "").await;
    assert!(got.text().contains("<Status>ON</Status>"), "{}", got.text());
    assert_eq!(
        lab.call("HEAD", "/lhb/a", &[], "")
            .await
            .header("x-amz-object-lock-legal-hold"),
        Some("ON")
    );
    assert!(denied(&lab.call("DELETE", &path, &[BYPASS], "").await));

    let off = lab
        .call(
            "PUT",
            "/lhb/a?legal-hold",
            &[],
            "<LegalHold><Status>OFF</Status></LegalHold>",
        )
        .await;
    assert_eq!(off.status, 200);
    assert!(
        lab.call("GET", "/lhb/a?legal-hold", &[], "")
            .await
            .text()
            .contains("<Status>OFF</Status>")
    );
    assert_eq!(lab.call("DELETE", &path, &[], "").await.status, 204);
    lab.stop().await;
}

#[tokio::test]
async fn the_bucket_default_reaches_new_objects_and_explicit_headers_override_it() {
    let lab = lab("default").await;
    // A bucket made without Object Lock refuses retention, holds and the headers that ask for them.
    assert_eq!(lab.call("PUT", "/plain", &[], "").await.status, 200);
    lab.call(
        "PUT",
        "/plain?versioning",
        &[],
        "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>",
    )
    .await;
    let id = lab.put("/plain/a", &[]).await;
    let _ = id;
    for refused in [
        lab.call("GET", "/plain/a?retention", &[], "").await,
        lab.retain("/plain/a", &[], "GOVERNANCE", SOON).await,
        lab.call(
            "PUT",
            "/plain/a?legal-hold",
            &[],
            "<LegalHold><Status>ON</Status></LegalHold>",
        )
        .await,
        lab.call(
            "PUT",
            "/plain/b",
            &[
                ("x-amz-object-lock-mode", "GOVERNANCE"),
                ("x-amz-object-lock-retain-until-date", SOON),
            ],
            "data",
        )
        .await,
    ] {
        assert_eq!(refused.status, 400, "{}", refused.text());
        assert!(
            refused.text().contains("<Code>InvalidRequest</Code>"),
            "{}",
            refused.text()
        );
    }
    assert_eq!(
        lab.call("GET", "/plain?object-lock", &[], "").await.status,
        404,
        "no configuration yet"
    );

    // Turned on for a versioned bucket, with a default of one day of GOVERNANCE.
    let config = "<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days></DefaultRetention></Rule></ObjectLockConfiguration>";
    assert_eq!(
        lab.call("PUT", "/plain?object-lock", &[], config)
            .await
            .status,
        200
    );
    let got = lab.call("GET", "/plain?object-lock", &[], "").await;
    assert!(got.text().contains("<Days>1</Days>"), "{}", got.text());
    // Versioning cannot be suspended any more.
    let suspend = lab
        .call(
            "PUT",
            "/plain?versioning",
            &[],
            "<VersioningConfiguration><Status>Suspended</Status></VersioningConfiguration>",
        )
        .await;
    assert_eq!(suspend.status, 409);

    let new = lab.put("/plain/new", &[]).await;
    let head = lab.call("HEAD", "/plain/new", &[], "").await;
    assert_eq!(head.header("x-amz-object-lock-mode"), Some("GOVERNANCE"));
    assert_eq!(
        head.header("x-amz-object-lock-retain-until-date"),
        Some("2023-11-15T22:13:20.000Z")
    );
    assert!(denied(
        &lab.call("DELETE", &format!("/plain/new?versionId={new}"), &[], "")
            .await
    ));
    // The object made before the default has none.
    assert_eq!(
        lab.call("HEAD", "/plain/a", &[], "")
            .await
            .header("x-amz-object-lock-mode"),
        None
    );

    // Explicit headers win over the default; a copy gets its own, not the source's.
    let own = lab
        .put(
            "/plain/own",
            &[
                ("x-amz-object-lock-mode", "COMPLIANCE"),
                ("x-amz-object-lock-retain-until-date", SOON),
                ("x-amz-object-lock-legal-hold", "ON"),
            ],
        )
        .await;
    let head = lab
        .call("HEAD", &format!("/plain/own?versionId={own}"), &[], "")
        .await;
    assert_eq!(head.header("x-amz-object-lock-mode"), Some("COMPLIANCE"));
    assert_eq!(head.header("x-amz-object-lock-legal-hold"), Some("ON"));
    let copy = lab
        .call(
            "PUT",
            "/plain/copy",
            &[("x-amz-copy-source", "/plain/own")],
            "",
        )
        .await;
    assert_eq!(copy.status, 200, "{}", copy.text());
    let head = lab.call("HEAD", "/plain/copy", &[], "").await;
    assert_eq!(
        head.header("x-amz-object-lock-mode"),
        Some("GOVERNANCE"),
        "the default, not COMPLIANCE"
    );
    assert_eq!(head.header("x-amz-object-lock-legal-hold"), None);

    // The headers are checked.
    let lonely = lab
        .call(
            "PUT",
            "/plain/x",
            &[("x-amz-object-lock-mode", "GOVERNANCE")],
            "d",
        )
        .await;
    assert_eq!(lonely.status, 400);
    assert!(
        lonely.text().contains("must both be supplied"),
        "{}",
        lonely.text()
    );
    let past = lab
        .call(
            "PUT",
            "/plain/x",
            &[
                ("x-amz-object-lock-mode", "GOVERNANCE"),
                (
                    "x-amz-object-lock-retain-until-date",
                    "2020-01-01T00:00:00Z",
                ),
            ],
            "d",
        )
        .await;
    assert_eq!(past.status, 400);
    assert!(
        past.text().contains("must be in the future"),
        "{}",
        past.text()
    );
    lab.stop().await;
}

#[tokio::test]
async fn a_multipart_upload_carries_its_lock_to_the_object() {
    let lab = lab("multipart").await;
    lab.lock_bucket("mpb").await;
    let start = lab
        .call(
            "POST",
            "/mpb/big?uploads",
            &[
                ("x-amz-object-lock-mode", "COMPLIANCE"),
                ("x-amz-object-lock-retain-until-date", SOON),
            ],
            "",
        )
        .await;
    assert_eq!(start.status, 200, "{}", start.text());
    let text = start.text();
    let id = text
        .split("<UploadId>")
        .nth(1)
        .and_then(|t| t.split("</UploadId>").next())
        .unwrap()
        .to_owned();
    let part = lab
        .call(
            "PUT",
            &format!("/mpb/big?partNumber=1&uploadId={id}"),
            &[],
            "only part",
        )
        .await;
    assert_eq!(part.status, 200, "{}", part.text());
    let etag = part.header("ETag").unwrap().to_owned();
    let done = lab
        .call(
            "POST",
            &format!("/mpb/big?uploadId={id}"),
            &[],
            &format!("<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>{etag}</ETag></Part></CompleteMultipartUpload>"),
        )
        .await;
    assert_eq!(done.status, 200, "{}", done.text());
    let version = done
        .text()
        .split("<VersionId>")
        .nth(1)
        .map(|t| t.split('<').next().unwrap().to_owned());
    let head = lab.call("HEAD", "/mpb/big", &[], "").await;
    assert_eq!(head.header("x-amz-object-lock-mode"), Some("COMPLIANCE"));
    let id = head
        .header("x-amz-version-id")
        .map(str::to_owned)
        .or(version)
        .unwrap();
    assert!(denied(
        &lab.call("DELETE", &format!("/mpb/big?versionId={id}"), &[], "")
            .await
    ));
    lab.stop().await;
}

#[tokio::test]
async fn lifecycle_does_not_remove_a_locked_version() {
    let lab = lab("lifecycle").await;
    lab.lock_bucket("lcb").await;
    let old = lab.put("/lcb/a", &[]).await;
    let held = lab.put("/lcb/b", &[]).await;
    lab.put("/lcb/b", &[]).await;
    lab.put("/lcb/a", &[]).await;
    assert_eq!(
        lab.retain("/lcb/a", &[], "COMPLIANCE", LATER).await.status,
        200,
        "the newest a"
    );
    // Lock the older versions of a and b, one by retention and one by hold.
    let r = lab
        .retain(&format!("/lcb/a?versionId={old}"), &[], "GOVERNANCE", LATER)
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    lab.call(
        "PUT",
        &format!("/lcb/b?legal-hold&versionId={held}"),
        &[],
        "<LegalHold><Status>ON</Status></LegalHold>",
    )
    .await;
    let rules = "<LifecycleConfiguration><Rule><ID>nc</ID><Status>Enabled</Status><Filter><Prefix></Prefix></Filter><NoncurrentVersionExpiration><NoncurrentDays>1</NoncurrentDays></NoncurrentVersionExpiration></Rule></LifecycleConfiguration>";
    assert_eq!(
        lab.call("PUT", "/lcb?lifecycle", &[], rules).await.status,
        200
    );
    lab.clock.advance(3 * DAY_MS);
    let swept = lab.s3.sweep_now("us-east-1").await.unwrap();
    assert_eq!(swept.actions, 0, "both noncurrent versions are locked");
    assert_eq!(
        lab.call("GET", &format!("/lcb/a?versionId={old}"), &[], "")
            .await
            .status,
        200
    );
    assert_eq!(
        lab.call("GET", &format!("/lcb/b?versionId={held}"), &[], "")
            .await
            .status,
        200
    );

    // Once the hold is off the next sweep takes the version.
    lab.call(
        "PUT",
        &format!("/lcb/b?legal-hold&versionId={held}"),
        &[],
        "<LegalHold><Status>OFF</Status></LegalHold>",
    )
    .await;
    assert_eq!(lab.s3.sweep_now("us-east-1").await.unwrap().actions, 1);
    assert_eq!(
        lab.call("GET", &format!("/lcb/b?versionId={held}"), &[], "")
            .await
            .status,
        404
    );
    lab.stop().await;
}

#[tokio::test]
async fn the_policy_status_says_whether_the_stored_policy_is_public() {
    let lab = lab("policy").await;
    assert_eq!(lab.call("PUT", "/ppb", &[], "").await.status, 200);
    let none = lab.call("GET", "/ppb?policyStatus", &[], "").await;
    assert_eq!(none.status, 404);
    assert!(none.text().contains("NoSuchBucketPolicy"));

    let private = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"AWS":"arn:aws:iam::111122223333:root"},"Action":"s3:GetObject","Resource":"arn:aws:s3:::ppb/*"}]}"#;
    assert_eq!(
        lab.call("PUT", "/ppb?policy", &[], private).await.status,
        204
    );
    let status = lab.call("GET", "/ppb?policyStatus", &[], "").await;
    assert_eq!(status.status, 200, "{}", status.text());
    assert!(
        status.text().contains("<IsPublic>false</IsPublic>"),
        "{}",
        status.text()
    );

    // A public policy needs the block off, as it does at the put.
    let off = "<PublicAccessBlockConfiguration><BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>false</BlockPublicPolicy><RestrictPublicBuckets>false</RestrictPublicBuckets></PublicAccessBlockConfiguration>";
    assert_eq!(
        lab.call("PUT", "/ppb?publicAccessBlock", &[], off)
            .await
            .status,
        200
    );
    let public = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":"s3:GetObject","Resource":"arn:aws:s3:::ppb/*"}]}"#;
    assert_eq!(
        lab.call("PUT", "/ppb?policy", &[], public).await.status,
        204
    );
    let status = lab.call("GET", "/ppb?policyStatus", &[], "").await;
    assert!(
        status.text().contains("<IsPublic>true</IsPublic>"),
        "{}",
        status.text()
    );
    let conditional = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"AWS":"*"},"Action":"s3:GetObject","Resource":"arn:aws:s3:::ppb/*","Condition":{"IpAddress":{"aws:SourceIp":"10.0.0.0/8"}}}]}"#;
    assert_eq!(
        lab.call("PUT", "/ppb?policy", &[], conditional)
            .await
            .status,
        204
    );
    let status = lab.call("GET", "/ppb?policyStatus", &[], "").await;
    assert!(
        status.text().contains("<IsPublic>false</IsPublic>"),
        "{}",
        status.text()
    );
    lab.stop().await;
}
