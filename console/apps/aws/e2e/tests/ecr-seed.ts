// An ECR repository with an image in it, made as a client makes one: the repository with the real AWS CLI, then a login token from
// GetAuthorizationToken and a push over the registry API (`/v2/...`, plain HTTP, path-style): a config, a layer and a manifest
// tagged `v1`. `bun e2e/tests/ecr-seed.ts http://127.0.0.1:46500 web` seeds a running one by hand.
import { createHash } from "node:crypto";
import { aws } from "../server";

const digest = (bytes: Uint8Array) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;

/** Makes repository `name` and pushes one image to it as `tag`; answers the repository's URI and the image's digest. */
export async function seedEcr(endpoint: string, name: string, tag = "v1"): Promise<{ uri: string; digest: string }> {
  const cli = (args: string[]) => {
    const r = aws(endpoint, args);
    if (r.code !== 0) throw new Error(`aws ${args.join(" ")}\n${r.out}`);
    return JSON.parse(r.out);
  };
  const uri: string = cli(["ecr", "create-repository", "--repository-name", name, "--output", "json"]).repository.repositoryUri;
  const token: string = cli(["ecr", "get-authorization-token", "--output", "json"]).authorizationData[0].authorizationToken;
  const auth = { Authorization: `Basic ${token}` };
  // localhost:<port>/<account>/<region>/<name>: the registry is the endpoint itself.
  const path = uri.slice(uri.indexOf("/"));
  const put = async (text: string) => {
    const bytes = new TextEncoder().encode(text);
    const d = digest(bytes);
    const r = await fetch(`${endpoint}/v2${path}/blobs/uploads/?digest=${d}`, { method: "POST", headers: auth, body: text });
    if (r.status !== 201) throw new Error(`blob push: ${r.status} ${await r.text()}`);
    return { digest: d, size: bytes.length };
  };
  const config = await put(JSON.stringify({ architecture: "arm64", os: "linux", seed: name }));
  const layer = await put(`the files of ${name}`.repeat(2000));
  const manifest = JSON.stringify({
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.manifest.v1+json",
    config: { mediaType: "application/vnd.oci.image.config.v1+json", ...config },
    layers: [{ mediaType: "application/vnd.oci.image.layer.v1.tar", ...layer }],
  });
  const r = await fetch(`${endpoint}/v2${path}/manifests/${tag}`, {
    method: "PUT",
    headers: { ...auth, "Content-Type": "application/vnd.oci.image.manifest.v1+json" },
    body: manifest,
  });
  if (r.status !== 201) throw new Error(`manifest push: ${r.status} ${await r.text()}`);
  return { uri, digest: digest(new TextEncoder().encode(manifest)) };
}

if (import.meta.main) {
  const [endpoint, name] = process.argv.slice(2);
  console.log(await seedEcr(endpoint, name ?? "web"));
}
