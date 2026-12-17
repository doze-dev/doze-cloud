"""ECR through boto3: repositories, tiny images, policies, tags, and what the registry-level calls answer.

COSTS NOTHING THAT STAYS: the images are a few hundred bytes (an empty layer and a two-line config), pushed through the registry's own
API (`/v2/`, as `docker push` does) because the layer calls are what doze-cloud does not serve. Every repository is force-deleted when
its test ends. Nothing here starts an image scan (billed when enhanced scanning is on), and nothing sets a registry-wide policy,
replication or scanning configuration.

NOT YET RECORDED: until someone records them (`bun tools/aws-rec/record.ts ecr`), every compared label is UNVERIFIED.

doze-cloud's `repositoryUri` is `localhost:<port>/<account>/<region>/<name>` (docs/aws/ecr.md) where AWS's is
`<account>.dkr.ecr.<region>.amazonaws.com/<name>`: the recording will show that difference on every repository that is made.
Scenarios that ask for what doze-cloud refuses by name (501) are marked xfail on doze-cloud, strictly.
"""

import base64
import gzip
import hashlib
import json
import os
import urllib.error
import urllib.request

import pytest

ON_DOZE = os.environ.get("CONFORMANCE_TARGET", "doze") == "doze"

DOCKER_MANIFEST = "application/vnd.docker.distribution.manifest.v2+json"
CONFIG_TYPE = "application/vnd.docker.container.image.v1+json"
LAYER_TYPE = "application/vnd.docker.image.rootfs.diff.tar.gzip"


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


class Image:
    """An image of one empty layer, the same bytes every time for the same `note`, so its digests are the same on both sides."""

    def __init__(self, note="a"):
        tar = b"\0" * 1024
        self.layer = gzip.compress(tar, mtime=0)
        self.config = json.dumps({
            "architecture": "amd64", "os": "linux", "config": {"Labels": {"note": note}},
            "rootfs": {"type": "layers", "diff_ids": [digest(tar)]}}, sort_keys=True, separators=(",", ":")).encode()
        self.manifest = json.dumps({
            "schemaVersion": 2, "mediaType": DOCKER_MANIFEST,
            "config": {"mediaType": CONFIG_TYPE, "size": len(self.config), "digest": digest(self.config)},
            "layers": [{"mediaType": LAYER_TYPE, "size": len(self.layer), "digest": digest(self.layer)}]},
            sort_keys=True, separators=(",", ":")).encode()
        self.digest = digest(self.manifest)


def push_blob(target, uri, token, data):
    """Upload one blob to the registry the way `docker push` does: open an upload, then close it with the digest."""
    host, _, path = uri.partition("/")
    base = f"{'https' if target.name == 'aws' else 'http'}://{host}"
    auth = {"Authorization": f"Basic {token}"}
    started = urllib.request.urlopen(urllib.request.Request(
        f"{base}/v2/{path}/blobs/uploads/", method="POST", headers=auth, data=b""))
    where = started.headers["Location"]
    if where.startswith("/"):
        where = base + where
    sep = "&" if "?" in where else "?"
    done = urllib.request.urlopen(urllib.request.Request(
        f"{where}{sep}digest={digest(data)}", method="PUT", data=data,
        headers={**auth, "Content-Type": "application/octet-stream"}))
    assert done.status == 201, done.status


@pytest.fixture
def repo(client, names, cleanup, target):
    """repo(label, **kw) -> (name, create response, a push function). The repository goes, images and all, when the test ends."""
    ecr = client("ecr")

    def make(label="repo", **kw):
        name = names(label)
        made = ecr.create_repository(repositoryName=name, **kw)
        cleanup(ecr.delete_repository, repositoryName=name, force=True)
        uri = made["repository"]["repositoryUri"]

        def push(image, tag=None):
            token = ecr.get_authorization_token()["authorizationData"][0]["authorizationToken"]
            for blob in (image.config, image.layer):
                push_blob(target, uri, token, blob)
            args = {"imageManifest": image.manifest.decode(), "imageManifestMediaType": DOCKER_MANIFEST}
            if tag:
                args["imageTag"] = tag
            return ecr.put_image(repositoryName=name, **args)

        return name, made, push

    return make


def test_repository_lifecycle(client, names, cleanup, snapshot):
    ecr = client("ecr")
    name = names("repo")
    snapshot.match("create", ecr.create_repository(repositoryName=name))
    cleanup(ecr.delete_repository, repositoryName=name, force=True)
    snapshot.error("create-again", lambda: ecr.create_repository(repositoryName=name))
    snapshot.match("describe", ecr.describe_repositories(repositoryNames=[name]))
    snapshot.match("listed", {"repositories": [r for r in ecr.describe_repositories()["repositories"] if name in r["repositoryName"]]})
    snapshot.error("describe-missing", lambda: ecr.describe_repositories(repositoryNames=[names("none")]))
    snapshot.error("describe-one-of-two-missing", lambda: ecr.describe_repositories(repositoryNames=[name, names("none")]))
    snapshot.match("delete", ecr.delete_repository(repositoryName=name))
    snapshot.error("delete-again", lambda: ecr.delete_repository(repositoryName=name))
    snapshot.error("describe-deleted", lambda: ecr.describe_repositories(repositoryNames=[name]))


def test_a_repository_with_a_path_and_settings(client, names, cleanup, snapshot):
    ecr = client("ecr")
    name = names("team") + "/app/web"
    snapshot.match("create", ecr.create_repository(
        repositoryName=name, imageTagMutability="IMMUTABLE", imageScanningConfiguration={"scanOnPush": True},
        tags=[{"Key": "team", "Value": "red"}]))
    cleanup(ecr.delete_repository, repositoryName=name, force=True)
    snapshot.match("describe", ecr.describe_repositories(repositoryNames=[name]))
    snapshot.match("tags", ecr.list_tags_for_resource(resourceArn=ecr.describe_repositories(
        repositoryNames=[name])["repositories"][0]["repositoryArn"]))


def test_repository_names_that_are_refused(client, names, snapshot):
    ecr = client("ecr")
    snapshot.error("uppercase", lambda: ecr.create_repository(repositoryName="Doze-Rec-Upper"))
    snapshot.error("leading-slash", lambda: ecr.create_repository(repositoryName="/doze-rec-slash"))
    snapshot.error("trailing-slash", lambda: ecr.create_repository(repositoryName="doze-rec-slash/"))
    snapshot.error("double-slash", lambda: ecr.create_repository(repositoryName="doze-rec-a//b"))
    snapshot.error("space", lambda: ecr.create_repository(repositoryName="doze-rec space"))
    snapshot.error("too-long", lambda: ecr.create_repository(repositoryName="doze-rec-" + "x" * 250))
    snapshot.error("bad-mutability", lambda: ecr.create_repository(repositoryName=names("repo"), imageTagMutability="SOMETIMES"))
    snapshot.error("bad-encryption-type", lambda: ecr.create_repository(
        repositoryName=names("repo"), encryptionConfiguration={"encryptionType": "ROT13"}))
    snapshot.error("kms-without-a-key-that-exists", lambda: ecr.create_repository(
        repositoryName=names("repo"), encryptionConfiguration={"encryptionType": "KMS", "kmsKey": "alias/" + names("none")}))
    snapshot.error("describe-names-and-max-results", lambda: ecr.describe_repositories(repositoryNames=["doze-rec-x"], maxResults=5))


def test_repositories_in_pages(client, names, cleanup, snapshot):
    ecr = client("ecr")
    stem = names("page")
    for i in range(3):
        n = f"{stem}-{i}"
        ecr.create_repository(repositoryName=n)
        cleanup(ecr.delete_repository, repositoryName=n, force=True)
    # A listing shows every repository of the account: walk it, keep this run's, and count the pages it took only for the ones kept.
    seen, token, pages = [], None, 0
    while True:
        r = ecr.describe_repositories(maxResults=1, **({"nextToken": token} if token else {}))
        pages += 1
        seen += [x["repositoryName"] for x in r["repositories"] if stem in x["repositoryName"]]
        token = r.get("nextToken")
        if not token:
            break
    snapshot.match("walked", {"kept": sorted(seen), "pagedAtAll": pages > 3})
    snapshot.error("bad-token", lambda: ecr.describe_repositories(nextToken="not-a-token"))


def test_repository_tags(client, names, cleanup, snapshot, repo):
    ecr = client("ecr")
    name, made, _ = repo(tags=[{"Key": "team", "Value": "red"}])
    arn = made["repository"]["repositoryArn"]
    snapshot.match("list", ecr.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    snapshot.match("tag", ecr.tag_resource(resourceArn=arn, tags=[{"Key": "team", "Value": "blue"}, {"Key": "env", "Value": "dev"}]))
    snapshot.match("list-after-tag", ecr.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    snapshot.match("untag", ecr.untag_resource(resourceArn=arn, tagKeys=["env", "never-there"]))
    snapshot.match("list-after-untag", ecr.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    missing = arn.replace(name, names("none"))
    snapshot.error("tag-missing", lambda: ecr.tag_resource(resourceArn=missing, tags=[{"Key": "a", "Value": "b"}]))
    snapshot.error("list-missing", lambda: ecr.list_tags_for_resource(resourceArn=missing))
    snapshot.error("untag-missing", lambda: ecr.untag_resource(resourceArn=missing, tagKeys=["a"]))
    snapshot.error("key-with-aws-prefix", lambda: ecr.tag_resource(resourceArn=arn, tags=[{"Key": "aws:mine", "Value": "x"}]))
    snapshot.error("empty-key", lambda: ecr.tag_resource(resourceArn=arn, tags=[{"Key": "", "Value": "x"}]))
    snapshot.error("not-an-arn", lambda: ecr.list_tags_for_resource(resourceArn="not-an-arn"))


def test_repository_settings(client, names, cleanup, snapshot, repo):
    ecr = client("ecr")
    name, _, _ = repo()
    snapshot.match("immutable", ecr.put_image_tag_mutability(repositoryName=name, imageTagMutability="IMMUTABLE"))
    snapshot.match("scan-on-push", ecr.put_image_scanning_configuration(
        repositoryName=name, imageScanningConfiguration={"scanOnPush": True}))
    snapshot.match("read-back", ecr.describe_repositories(repositoryNames=[name]))
    snapshot.match("mutable-again", ecr.put_image_tag_mutability(repositoryName=name, imageTagMutability="MUTABLE"))
    snapshot.error("bad-mutability", lambda: ecr.put_image_tag_mutability(repositoryName=name, imageTagMutability="SOMETIMES"))
    snapshot.error("mutability-of-a-missing-repository", lambda: ecr.put_image_tag_mutability(
        repositoryName=names("none"), imageTagMutability="IMMUTABLE"))
    snapshot.error("scanning-of-a-missing-repository", lambda: ecr.put_image_scanning_configuration(
        repositoryName=names("none"), imageScanningConfiguration={"scanOnPush": True}))


def test_images(client, names, cleanup, snapshot, repo):
    ecr = client("ecr")
    name, _, push = repo()
    one, two = Image("one"), Image("two")
    snapshot.match("push-one", push(one, "v1"))
    snapshot.match("push-one-under-a-second-tag", push(one, "stable"))
    snapshot.match("push-two-untagged", push(two))
    snapshot.match("describe", ecr.describe_images(repositoryName=name), unordered=("imageDetails",))
    snapshot.match("describe-by-tag", ecr.describe_images(repositoryName=name, imageIds=[{"imageTag": "v1"}]))
    snapshot.match("describe-by-digest", ecr.describe_images(repositoryName=name, imageIds=[{"imageDigest": two.digest}]))
    snapshot.error("describe-missing-tag", lambda: ecr.describe_images(repositoryName=name, imageIds=[{"imageTag": "nope"}]))
    snapshot.match("list", ecr.list_images(repositoryName=name), unordered=("imageIds",))
    snapshot.match("list-tagged", ecr.list_images(repositoryName=name, filter={"tagStatus": "TAGGED"}), unordered=("imageIds",))
    snapshot.match("list-untagged", ecr.list_images(repositoryName=name, filter={"tagStatus": "UNTAGGED"}))
    snapshot.match("get-by-tag", ecr.batch_get_image(repositoryName=name, imageIds=[{"imageTag": "v1"}]))
    snapshot.match("get-accepting-the-manifest-type", ecr.batch_get_image(
        repositoryName=name, imageIds=[{"imageTag": "v1"}], acceptedMediaTypes=[DOCKER_MANIFEST]))
    snapshot.match("get-missing", ecr.batch_get_image(repositoryName=name, imageIds=[{"imageTag": "nope"}]))
    snapshot.error("delete-repository-that-has-images", lambda: ecr.delete_repository(repositoryName=name))
    snapshot.match("delete-one-tag", ecr.batch_delete_image(repositoryName=name, imageIds=[{"imageTag": "stable"}]))
    snapshot.match("tags-left", ecr.describe_images(repositoryName=name, imageIds=[{"imageDigest": one.digest}]))
    snapshot.match("delete-missing", ecr.batch_delete_image(repositoryName=name, imageIds=[{"imageTag": "nope"}]))
    snapshot.match("delete-the-rest", ecr.batch_delete_image(
        repositoryName=name, imageIds=[{"imageDigest": one.digest}, {"imageDigest": two.digest}]), unordered=("imageIds",))
    snapshot.match("empty-now", ecr.list_images(repositoryName=name))


def test_images_that_are_refused(client, names, snapshot, repo):
    ecr = client("ecr")
    name, _, push = repo()
    one = Image("one")
    snapshot.match("push", push(one, "v1"))
    snapshot.outcome("same-image-same-tag", lambda: ecr.put_image(
        repositoryName=name, imageManifest=one.manifest.decode(), imageTag="v1", imageManifestMediaType=DOCKER_MANIFEST))
    snapshot.match("immutable", ecr.put_image_tag_mutability(repositoryName=name, imageTagMutability="IMMUTABLE"))
    other = Image("other")
    snapshot.outcome("move-a-tag-on-an-immutable-repository-before-its-layers-are-there", lambda: ecr.put_image(
        repositoryName=name, imageManifest=other.manifest.decode(), imageTag="v1", imageManifestMediaType=DOCKER_MANIFEST))
    snapshot.error("layers-that-are-not-there", lambda: ecr.put_image(
        repositoryName=name, imageManifest=other.manifest.decode(), imageTag="v2", imageManifestMediaType=DOCKER_MANIFEST))
    snapshot.error("manifest-that-is-not-json", lambda: ecr.put_image(repositoryName=name, imageManifest="not json", imageTag="v3"))
    snapshot.error("manifest-of-an-unknown-schema", lambda: ecr.put_image(
        repositoryName=name, imageManifest=json.dumps({"schemaVersion": 7}), imageTag="v3"))
    snapshot.error("tag-with-a-space", lambda: ecr.put_image(
        repositoryName=name, imageManifest=one.manifest.decode(), imageTag="a tag", imageManifestMediaType=DOCKER_MANIFEST))
    snapshot.error("put-in-a-missing-repository", lambda: ecr.put_image(
        repositoryName=names("none"), imageManifest=one.manifest.decode(), imageTag="v1"))


def test_what_a_missing_repository_answers(client, names, snapshot):
    ecr = client("ecr")
    gone = names("none")
    snapshot.error("describe-images", lambda: ecr.describe_images(repositoryName=gone))
    snapshot.error("list-images", lambda: ecr.list_images(repositoryName=gone))
    snapshot.error("batch-get", lambda: ecr.batch_get_image(repositoryName=gone, imageIds=[{"imageTag": "v1"}]))
    snapshot.error("batch-delete", lambda: ecr.batch_delete_image(repositoryName=gone, imageIds=[{"imageTag": "v1"}]))
    snapshot.error("delete", lambda: ecr.delete_repository(repositoryName=gone, force=True))
    snapshot.error("get-lifecycle-policy", lambda: ecr.get_lifecycle_policy(repositoryName=gone))
    snapshot.error("get-repository-policy", lambda: ecr.get_repository_policy(repositoryName=gone))
    snapshot.error("delete-repository-policy", lambda: ecr.delete_repository_policy(repositoryName=gone))
    snapshot.error("preview", lambda: ecr.start_lifecycle_policy_preview(repositoryName=gone))
    snapshot.error("get-preview", lambda: ecr.get_lifecycle_policy_preview(repositoryName=gone))


POLICY = {"rules": [
    {"rulePriority": 1, "description": "keep ten tagged", "selection": {
        "tagStatus": "tagged", "tagPrefixList": ["v"], "countType": "imageCountMoreThan", "countNumber": 10},
     "action": {"type": "expire"}},
    {"rulePriority": 2, "description": "drop untagged after a week", "selection": {
        "tagStatus": "untagged", "countType": "sinceImagePushed", "countUnit": "days", "countNumber": 7},
     "action": {"type": "expire"}}]}


def test_lifecycle_policy(client, names, snapshot, repo, eventually):
    ecr = client("ecr")
    name, _, _ = repo()
    snapshot.error("get-before", lambda: ecr.get_lifecycle_policy(repositoryName=name))
    snapshot.error("delete-before", lambda: ecr.delete_lifecycle_policy(repositoryName=name))
    snapshot.match("put", ecr.put_lifecycle_policy(repositoryName=name, lifecyclePolicyText=json.dumps(POLICY)))
    snapshot.match("get", ecr.get_lifecycle_policy(repositoryName=name))
    snapshot.match("replace", ecr.put_lifecycle_policy(
        repositoryName=name, lifecyclePolicyText=json.dumps({"rules": POLICY["rules"][:1]})))
    snapshot.match("start-preview", ecr.start_lifecycle_policy_preview(repositoryName=name))
    done = eventually(lambda: _complete(ecr.get_lifecycle_policy_preview(repositoryName=name)))
    snapshot.match("preview-when-done", done)
    snapshot.match("delete", ecr.delete_lifecycle_policy(repositoryName=name))
    snapshot.error("get-after", lambda: ecr.get_lifecycle_policy(repositoryName=name))


def _complete(r):
    assert r["status"] != "IN_PROGRESS", r["status"]
    return r


def test_lifecycle_policies_that_are_refused(client, names, snapshot, repo):
    ecr = client("ecr")
    name, _, _ = repo()

    def put(text):
        # botocore refuses a text shorter than 100 characters before it sends anything; trailing blanks are still JSON.
        return lambda: ecr.put_lifecycle_policy(repositoryName=name, lifecyclePolicyText=text.ljust(100))

    rule = {"rulePriority": 1, "selection": {"tagStatus": "untagged", "countType": "imageCountMoreThan", "countNumber": 1},
            "action": {"type": "expire"}}
    snapshot.error("not-json", put("not json"))
    snapshot.error("no-rules", put(json.dumps({"rules": []})))
    snapshot.error("no-selection", put(json.dumps({"rules": [{"rulePriority": 1, "action": {"type": "expire"}}]})))
    snapshot.error("same-priority-twice", put(json.dumps({"rules": [rule, {**rule, "selection": {
        "tagStatus": "tagged", "tagPrefixList": ["x"], "countType": "imageCountMoreThan", "countNumber": 1}}]})))
    snapshot.error("untagged-with-a-prefix", put(json.dumps({"rules": [{**rule, "selection": {**rule["selection"], "tagPrefixList": ["x"]}}]})))
    snapshot.error("tagged-without-a-prefix", put(json.dumps({"rules": [{**rule, "selection": {**rule["selection"], "tagStatus": "tagged"}}]})))
    snapshot.error("count-below-one", put(json.dumps({"rules": [{**rule, "selection": {**rule["selection"], "countNumber": 0}}]})))
    snapshot.error("unknown-count-type", put(json.dumps({"rules": [{**rule, "selection": {**rule["selection"], "countType": "whenever"}}]})))
    snapshot.error("unknown-action", put(json.dumps({"rules": [{**rule, "action": {"type": "archive"}}]})))
    snapshot.error("two-any-rules", put(json.dumps({"rules": [
        {**rule, "selection": {"tagStatus": "any", "countType": "imageCountMoreThan", "countNumber": 5}},
        {**rule, "rulePriority": 2, "selection": {"tagStatus": "any", "countType": "imageCountMoreThan", "countNumber": 9}}]})))
    snapshot.error("preview-without-a-policy", lambda: ecr.start_lifecycle_policy_preview(repositoryName=name))
    snapshot.error("get-preview-without-one", lambda: ecr.get_lifecycle_policy_preview(repositoryName=name))


def test_repository_policy(client, names, snapshot, repo, target):
    ecr = client("ecr")
    name, _, _ = repo()
    doc = {"Version": "2012-10-17", "Statement": [{
        "Sid": "pull", "Effect": "Allow", "Principal": {"AWS": f"arn:aws:iam::{target.account}:root"},
        "Action": ["ecr:GetDownloadUrlForLayer", "ecr:BatchGetImage", "ecr:BatchCheckLayerAvailability"]}]}
    snapshot.error("get-before", lambda: ecr.get_repository_policy(repositoryName=name))
    snapshot.error("delete-before", lambda: ecr.delete_repository_policy(repositoryName=name))
    snapshot.match("set", ecr.set_repository_policy(repositoryName=name, policyText=json.dumps(doc)))
    snapshot.match("get", ecr.get_repository_policy(repositoryName=name))
    snapshot.match("set-again", ecr.set_repository_policy(repositoryName=name, policyText=json.dumps(doc), force=True))
    snapshot.error("not-json", lambda: ecr.set_repository_policy(repositoryName=name, policyText="not json"))
    snapshot.error("no-principal", lambda: ecr.set_repository_policy(repositoryName=name, policyText=json.dumps({
        "Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Action": ["ecr:BatchGetImage"]}]})))
    # AWS 2026-12-17 accepts it: a repository policy is not checked against the service's own actions.
    snapshot.outcome("action-of-another-service", lambda: ecr.set_repository_policy(repositoryName=name, policyText=json.dumps({
        "Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"AWS": f"arn:aws:iam::{target.account}:root"},
                                                "Action": ["s3:GetObject"]}]})))
    snapshot.error("missing-repository", lambda: ecr.set_repository_policy(repositoryName=names("none"), policyText=json.dumps(doc)))
    snapshot.match("delete", ecr.delete_repository_policy(repositoryName=name))
    snapshot.error("get-after", lambda: ecr.get_repository_policy(repositoryName=name))


def test_the_login_token(client, snapshot):
    ecr = client("ecr")
    got = ecr.get_authorization_token()
    snapshot.match("token", got, opaque=("authorizationToken",))
    user, _, secret = base64.b64decode(got["authorizationData"][0]["authorizationToken"]).decode().partition(":")
    assert user == "AWS" and secret
    snapshot.match("token-for-the-account-id", ecr.get_authorization_token(registryIds=[client("sts").get_caller_identity()["Account"]]),
                   opaque=("authorizationToken",))
    # AWS 2026-12-17 answers a token for a registry that is not the caller's; what it says is the question.
    snapshot.outcome("token-for-another-registry", lambda: ecr.get_authorization_token(registryIds=["000000000001"]),
                     opaque=("authorizationToken",))
    snapshot.error("token-for-a-malformed-registry", lambda: ecr.get_authorization_token(registryIds=["abc"]))


def test_registry_settings_as_they_stand(client, snapshot):
    """Reads of what is account-wide on AWS. Nothing is changed. doze-cloud keeps these as accepted and answers its own defaults."""
    ecr = client("ecr")
    snapshot.outcome("registry", lambda: ecr.describe_registry())
    snapshot.outcome("registry-policy", lambda: ecr.get_registry_policy())
    snapshot.outcome("scanning", lambda: ecr.get_registry_scanning_configuration())
    snapshot.outcome("account-setting", lambda: ecr.get_account_setting(name="BASIC_SCAN_TYPE_VERSION"))
    snapshot.outcome("account-setting-unknown", lambda: ecr.get_account_setting(name="NOT_A_SETTING"))
    snapshot.outcome("pull-through-rules", lambda: ecr.describe_pull_through_cache_rules())
    snapshot.outcome("creation-templates", lambda: ecr.describe_repository_creation_templates())
    snapshot.outcome("signing", lambda: ecr.get_signing_configuration())


@pytest.mark.xfail(ON_DOZE, strict=True, reason="doze-cloud refuses the layer API by name (501): clients push through /v2/")
def test_the_layer_calls(client, names, snapshot, repo):
    ecr = client("ecr")
    name, _, _ = repo()
    layer = Image("layers").layer
    snapshot.match("not-there", ecr.batch_check_layer_availability(repositoryName=name, layerDigests=[digest(layer)]))
    snapshot.outcome("bad-digest", lambda: ecr.batch_check_layer_availability(repositoryName=name, layerDigests=["nope"]))
    snapshot.error("download-a-layer-that-is-not-there", lambda: ecr.get_download_url_for_layer(repositoryName=name, layerDigest=digest(layer)))
    snapshot.error("check-in-a-missing-repository", lambda: ecr.batch_check_layer_availability(
        repositoryName=names("none"), layerDigests=[digest(layer)]))
    snapshot.error("complete-an-upload-that-was-never-started", lambda: ecr.complete_layer_upload(
        repositoryName=name, uploadId="00000000-0000-0000-0000-000000000000", layerDigests=[digest(layer)]))
    snapshot.error("upload-a-part-to-an-upload-that-was-never-started", lambda: ecr.upload_layer_part(
        repositoryName=name, uploadId="00000000-0000-0000-0000-000000000000", partFirstByte=0, partLastByte=len(layer) - 1,
        layerPartBlob=layer))


def test_scan_findings_and_replication_status_of_an_image_that_is_not_there(client, names, snapshot, repo):
    ecr = client("ecr")
    name, _, push = repo()
    one = Image("one")
    push(one, "v1")
    snapshot.error("findings-before-any-scan", lambda: ecr.describe_image_scan_findings(
        repositoryName=name, imageId={"imageTag": "v1"}))
    snapshot.error("findings-of-a-missing-image", lambda: ecr.describe_image_scan_findings(
        repositoryName=name, imageId={"imageTag": "nope"}))
    snapshot.error("replication-status-of-a-missing-image", lambda: ecr.describe_image_replication_status(
        repositoryName=name, imageId={"imageTag": "nope"}))
    snapshot.error("findings-in-a-missing-repository", lambda: ecr.describe_image_scan_findings(
        repositoryName=names("none"), imageId={"imageTag": "v1"}))
