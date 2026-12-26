# ECR in doze-cloud: a registry for your images

doze-cloud runs ECR: the API (repositories, images, lifecycle policies, login tokens) and the registry itself,
the OCI distribution API that `docker`, `podman`, `crane` and `skopeo` speak. Images are kept under the data directory; nothing
is fetched from or sent to AWS.

## Push and pull

```sh
eval "$(doze-cloud aws env)"
aws ecr create-repository --repository-name team/app
# "repositoryUri": "localhost:4566/000000000000/us-east-1/team/app"

aws ecr get-login-password | docker login --username AWS --password-stdin localhost:4566
docker tag app:dev localhost:4566/000000000000/us-east-1/team/app:dev
docker push localhost:4566/000000000000/us-east-1/team/app:dev
docker pull localhost:4566/000000000000/us-east-1/team/app:dev
```

A repository has two addresses, and `repositoryUri` gives the one that works where doze-cloud runs:

| Address | Form | When |
|---|---|---|
| By path | `localhost:<port>/<account>/<region>/<repository>` over plain HTTP | doze-cloud on its own, the endpoint is on this machine |
| By host | `<account>.dkr.ecr.<region>.<instance name>:<port>/<repository>` over plain HTTP | doze-cloud inside doze, which gives it a name (`000000000000.dkr.ecr.us-east-1.aws.shop.doze:4566/team/app`) |

The by-host address has the port of the project's AWS address (4566) and is plain HTTP, as that address is. It is not served
over https: the same name without the port reaches the console, which refuses it. The `proxyEndpoint` of
`GetAuthorizationToken` begins with `https://` there, as AWS's does; the port behind it speaks HTTP.

The login is ECR's: user `AWS`, password from `GetAuthorizationToken` (`aws ecr get-login-password`), valid 12 hours. Without it
the registry answers 401 with a `Basic` challenge, which is what makes `docker login` and credential helpers work. A token opens
the registry of the account that asked for it, in every region.

An image reference to real ECR (`123456789012.dkr.ecr.eu-west-1.amazonaws.com/team/app:dev`) names the repository `team/app` of
that account and region here: `aws_ecr::uri::parse` reads every form (real, by host, by path), for code in doze that runs images.

## What works

- Repositories: create, describe, delete (`force` removes the images too), tags, tag mutability (`MUTABLE`, `IMMUTABLE`, and the
  `_WITH_EXCLUSION` forms with their filters), scan-on-push and encryption settings stored and shown.
- Images: pushed through the registry or `PutImage`; `DescribeImages` (tags, digest, size, pushed and last pulled times, media
  types), `ListImages` with tag status filters, `BatchGetImage`, `BatchDeleteImage`. A manifest list or OCI index and the
  manifests it names are kept together; one named by an index cannot be deleted while the index is there.
- The registry refuses what ECR refuses: a push to a repository that does not exist (`NAME_UNKNOWN`; there is no create on push),
  and moving an immutable tag (`TAG_INVALID`). Pushing the same image under the same tag again is not a move.
- Lifecycle policies: put, get, delete, preview, and applied: when put, after every push, and every ten minutes while ECR answers
  calls. Rules by tag status, prefixes and wildcard patterns, image count and age, in priority order, as AWS documents them.
- The registry's settings: registry policy, scanning and replication configuration, signing configuration, account settings and
  repository creation templates, answered as ECR answers them before and after they are set. Nothing acts on them.
- `DescribeImageScanFindings` answers `ScanNotFoundException` (no image has been scanned) and `DescribeImageReplicationStatus` answers
  no statuses (no image has been copied).
- `doze-cloud aws data` lists each repository with its images and bytes, empties one (its images go, the repository stays), and resets
  ECR; `doze-cloud aws data compact` also frees the bytes of deleted images.

## Stored only

Accepted with 200, kept, and not acted on (the answer carries `X-Doze-Held`): pull-through cache rules, and the other operations
`docs/aws/COMPATIBILITY.md` lists as stored. A repository policy is checked to be a policy, stored and returned, and not evaluated:
the registry asks only for the login.

## Not built

Refused with 501 by name (`docs/aws/COMPATIBILITY.md` has the list): image scanning (`StartImageScan`: there is no vulnerability
database), replication backfills (nothing is copied), validating
a pull-through cache rule (nothing is pulled from upstream), the layer API (`InitiateLayerUpload` and its kin: clients push through
the registry API instead), image signing status, referrers and archive storage, and pull-time exclusions.

## Container engines on a Mac

doze-cloud listens on the Mac. Docker Desktop, Colima, OrbStack and Podman run their engine in a virtual machine, and it is the
engine, not the `docker` command, that pushes and pulls. So the registry must be reachable from that machine, and the engine must
accept a registry over plain HTTP. What each engine's own documentation says (read 2026-12-12):

| Engine | Reaching the Mac from inside | Allowing a plain-HTTP registry |
|---|---|---|
| Docker Desktop | `host.docker.internal` ([networking how-tos](https://docs.docker.com/desktop/features/networking/networking-how-tos/)) | `insecure-registries` in `$HOME/.docker/daemon.json`, editable in the Dashboard ([settings](https://docs.docker.com/desktop/settings-and-maintenance/settings/), [dockerd](https://docs.docker.com/reference/cli/dockerd/)) |
| Colima | not stated | `colima start --edit`, then `docker: insecure-registries:` ([FAQ](https://github.com/abiosoft/colima/blob/main/docs/FAQ.md)) |
| OrbStack | `host.docker.internal` ([network](https://docs.orbstack.dev/docker/network)) | `orb config docker`, or `~/.orbstack/config/docker.json` then `orb restart docker` ([engine config](https://docs.orbstack.dev/docker/)) |
| Podman (machine) | `host.containers.internal`, `host.docker.internal` ([podman run](https://docs.podman.io/en/latest/markdown/podman-run.1.html)) | `insecure = true` for the registry in `registries.conf`, or `podman push --tls-verify=false` ([registries.conf](https://github.com/containers/image/blob/main/docs/containers-registries.conf.5.md), [podman push](https://docs.podman.io/en/latest/markdown/podman-push.1.html)) |

Docker treats registries on 127.0.0.0/8 as insecure without being told, and says not to rely on it. No engine's documentation
says that `localhost:<port>` in an image reference reaches the Mac, so the by-path address may need the engine's name for the Mac
(`host.docker.internal:<port>/...`) and that name in its insecure registries. Inside doze, the by-host address needs its
`<host>:4566` in the insecure registries of the engine too, doze's own included. A tool that pushes from the Mac itself reaches `localhost`
directly: `crane` does, and treats `localhost` as plain HTTP on its own.

## How it is built

The registry is the doze SDK's `doze-oci-registry` crate (request handling over a content store), served by doze-cloud on its own
port. ECR adds, in `crates/aws-ecr`: the login check, the path form (the account and region prefix taken off on the way in and put
back on `Location` and `Link`), the catalog, the refusals above, and the records ECR keeps of what was pushed, deleted and pulled.
Uploads stream through: a layer is never held whole in memory, and the gateway's body limit for API calls does not apply.

There is one content store per region and account, under `<data>/ecr/registry/<region>/<account>`. A layer shared by two
repositories is stored once. Deleted images free their bytes once they are an hour old (the time a push in progress may take
between its first layer and its manifest), at the next collection: after deletes, at most every five minutes, and on
`doze-cloud aws data compact`.

What doze-cloud builds on top of the SDK crate today, and would rather the crate did (`doze-oci-registry`, sdk-v0.12.0):

- **Keeping untagged manifests.** The crate's collector removes a manifest nothing tags once its grace has passed; ECR keeps an
  untagged image until it is deleted. doze-cloud asks after every manifest ECR still lists (`HEAD` by digest, which the crate
  counts as use) before each collection. A collector mode that keeps every manifest link, removing only what was deleted, would
  make that pass unnecessary.
- **Deleting a repository** (its links and tags at once). Today each manifest is deleted in turn and the empty repository stays
  in the store, unseen because ECR's records no longer name it.
- **A hook before a tag moves**, so tag immutability is enforced inside the crate's own lock. doze-cloud checks in the ECR actor
  before handing the manifest to the crate, which leaves a narrow window between two pushes of one tag at the same instant.
- **Listing without HTTP**: repositories, tags and a manifest's bytes as calls, rather than requests made to the crate and parsed.
