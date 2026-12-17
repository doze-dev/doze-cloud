"""Where doze-aws differs from AWS on purpose.

A difference the suite finds is a bug until somebody decides otherwise. This
file is where that decision is written down: the scenario and label, and the
reason. A listed difference does not fail the run; it is counted and printed
in the summary every time, so it stays a decision rather than becoming a habit.

It ratchets in both directions. A difference that is not listed fails. A
listing that no longer differs fails too — fix the behaviour and the entry has
to go with it.

Key: "<module>::<test>::<label>".
"""

# Meant to stay nearly empty: doze-aws is not more forgiving than AWS.
# What belongs here is only what cannot exist on a laptop at all, or what an
# owner-chosen default trades for local ease while a flag gives AWS's answer.
DEVIATIONS = {
    # An ECR repository's address is one that docker can push to on this machine: AWS's registry host does not exist on a laptop, so
    # repositoryUri is `localhost:<port>/<account>/<region>/<name>` at a loopback endpoint (docs/aws/ecr.md). Every other member of
    # these answers is AWS's. Listed in docs/aws/compatibility-notes.toml.
    "test_ecr::test_repository_lifecycle::create":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_repository_lifecycle::describe":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_repository_lifecycle::listed":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_repository_lifecycle::delete":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_a_repository_with_a_path_and_settings::create":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_a_repository_with_a_path_and_settings::describe":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    "test_ecr::test_repository_settings::read-back":
        "repositoryUri names doze-cloud's own registry: AWS's registry host does not exist on a laptop",
    # `docker login` files a password under the host it logged in to and looks it up by the host of the image it pushes, so
    # proxyEndpoint has to be repositoryUri's host, `localhost:<port>`, whichever loopback address the caller used.
    "test_ecr::test_the_login_token::token":
        "proxyEndpoint is repositoryUri's host (localhost:<port>): docker login finds a password by the host it pushes to",
    "test_ecr::test_the_login_token::token-for-the-account-id":
        "proxyEndpoint is repositoryUri's host (localhost:<port>): docker login finds a password by the host it pushes to",
    "test_ecr::test_the_login_token::token-for-another-registry":
        "proxyEndpoint is repositoryUri's host (localhost:<port>): docker login finds a password by the host it pushes to",
    # Recorded 2026-11-19; each listed in docs/aws/compatibility-notes.toml.
    "test_logs_insights::test_insights_queries::record":
        "a record's pagination tokens and its stream's creation time are AWS's own",
    "test_logs_insights::test_insights_queries::described":
        "the rewritten query carries each run's own clock; the caller doze-cloud knows is not an IAM session",
    "test_logs_insights::test_live_tail::tailed":
        "doze-cloud delivers events as they are written; AWS delivered none within the minute",
    "test_logs_insights::test_export_task::objects":
        "doze-cloud exports the events written just before; AWS's export ran before they were exportable",
    "test_dynamodb::test_streams_api::describe":
        "a table's stream has one shard locally; AWS gave a new table four",
    "test_dynamodb::test_point_in_time_restore::too-early":
        "the restorable window in the message is each run's own clock",
    "test_dynamodb::test_export_and_import::layout":
        "an export writes one data file; AWS writes one per partition",
    # The owner chose (2026-11-18) to keep words where AWS answers an empty message: listed in docs/aws/compatibility-notes.toml.
    "test_ssm::test_service_settings::unknown-setting":
        "AWS's message is empty; doze-cloud names the setting (owner's choice, 2026-11-18)",
    # AWS reads the last invocation's EndTimestamp apart from the execution's (two clock readings in its own pipeline); doze-aws
    # ends both at one instant, and faking an offset would be inventing data. Listed in docs/aws/compatibility-notes.toml.
    "test_lambda_durable::test_durable_execution_with_a_wait_and_a_callback::history-newest-first":
        "the last invocation ends at the instant the execution does; AWS takes two readings",
    # AWS answers a virtual-hosted URL on its own host (https://<bucket>.s3.amazonaws.com/<key>); that host cannot exist locally,
    # so doze-aws answers the URL that fetches the object from itself (<endpoint>/<bucket>/<key>, path style).
    "test_s3::test_multipart_upload::complete":
        "Location names doze-cloud's own address: AWS's S3 host does not exist on a laptop",
    # The default gateway trusts signatures (it has no secret keys to check them with), so a SigV2 presigned PUT whose signature
    # does not cover the Content-Type urllib adds is served. `--auth verify` refuses it with 403 as AWS does (aws-auth sigv2 tests).
    "test_s3::test_presigned_urls::put":
        "signatures are trusted by default; --auth verify refuses this PUT as AWS does",
    "test_s3::test_presigned_urls::what-the-put-wrote":
        "follows from the trusted PUT above: the object exists locally, not on AWS",
    # `--iam soft` (the default) logs a refusal and serves the request; `--iam enforce` refuses the anonymous read as AWS does.
    "test_s3::test_anonymous_reads_need_a_public_grant::anonymous-denied":
        "--iam soft (the default) logs the refusal and serves; --iam enforce refuses as AWS does",
    # Recorded 2026-12-17; each listed in docs/aws/compatibility-notes.toml.
    "test_ecs::test_services_listed_in_pages::first-page":
        "AWS lists services in no promised order (svc1 before svc0) and its token is random; doze-cloud lists them by name",
    "test_ecs::test_services_listed_in_pages::describe-many":
        "currentServiceDeployment is there while AWS's scheduler has not caught up (one of two identical services had it); "
        "doze-cloud does not show it",
    # Recorded 2026-12-17. AWS holds a new domain Pending until its owner publishes DKIM and MX records in public DNS, which
    # nobody can do for a laptop, and an identity that is not verified cannot send. Listed in docs/aws/compatibility-notes.toml.
    "test_ses::test_a_domain_identity_through_v1::verification":
        "a domain is verified when it is made: nobody can publish DNS records for a laptop",
    "test_ses::test_a_domain_identity_through_v1::dkim-attributes":
        "a domain's DKIM is verified when it is made: nobody can publish DNS records for a laptop",
    "test_ses::test_a_domain_identity_through_v1::mail-from-after":
        "a MAIL FROM domain is verified when it is set: nobody can publish its MX record for a laptop",
    "test_sesv2::test_a_domain_identity::create":
        "Status and VerifiedForSendingStatus: a domain is verified when it is made (nobody can publish DNS records for a laptop)",
    "test_sesv2::test_a_domain_identity::get":
        "the statuses and VerificationInfo's two times: a domain is verified when it is made",
    "test_sesv2::test_a_domain_identity::listed":
        "VerificationStatus and SendingEnabled: a domain is verified when it is made, so it can send",
    "test_sesv2::test_a_domain_identity::dkim-key-length":
        "DkimStatus: DKIM is verified at once. DkimTokens are random for every identity (the scenario compares them as they are)",
    "test_sesv2::test_a_domain_identity::after-the-changes":
        "the statuses (MailFromDomainStatus too) and VerificationInfo's two times: a domain and its MAIL FROM are verified at once",
    "test_sesv2::test_a_domain_made_with_options::create":
        "Status and VerifiedForSendingStatus: a domain is verified when it is made",
    "test_sesv2::test_a_domain_made_with_options::get":
        "the statuses and VerificationInfo's two times: a domain is verified when it is made",
    # A test render begins with the time it was made, and a two-part one has a random boundary. Everything else is AWS's, byte
    # for byte (aws-ses tests/templates.rs, with the clock held still).
    "test_ses::test_v1_templates_that_are_refused::render":
        "the rendered message's Date header is each run's own clock",
    "test_sesv2::test_email_templates::render":
        "the rendered message's Date header is each run's own clock, and its MIME boundary is made per render",
    # The recording account is in SES's sandbox. doze-cloud is out of it unless `--ses-sandbox` is on, so an application can
    # mail any address it likes locally; nothing is delivered anyway.
    "test_ses::test_what_v1_says_about_the_account::quota":
        "production quota by default (--ses-sandbox gives 200 and 1); SentLast24Hours counts the module's earlier sends, not made on AWS",
    "test_sesv2::test_what_v2_says_about_the_account::account":
        "ProductionAccessEnabled and the quota: out of the sandbox by default; --ses-sandbox answers as the recording account does",
    "test_sesv2::test_what_v2_says_about_the_account::import-jobs":
        "AWS refuses because the recording account is in the sandbox; doze-cloud is out of it by default",
}
