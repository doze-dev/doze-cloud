// Writes models/aws-services.tsv: one line for every AWS service, with the names a request to it carries and the protocols it
// answers in. It is read from the `metadata` block at the head of each service's newest model in botocore (Apache-2.0), the
// model set the AWS SDK for Python is built from: only the first few kilobytes of each file are fetched. Names only, never a
// whole model: `cargo xtask codegen` turns the file into aws-gateway's table of the services doze-cloud does not run.
//   bun tools/models/services.ts [botocore commit]     (default: the head of botocore's develop branch)
// Needs `gh` signed in (the tree listing) and the network. Run by hand; record the commit in models/PROVENANCE.md.
import { $ } from "bun";

const OUT = new URL("../../models/aws-services.tsv", import.meta.url).pathname;
const commit = process.argv[2] ?? (await $`gh api repos/boto/botocore/commits/develop --jq .sha`.text()).trim();
const tree = JSON.parse(await $`gh api ${`repos/boto/botocore/git/trees/${commit}?recursive=1`}`.text()) as {
  truncated: boolean;
  tree: { path: string }[];
};
if (tree.truncated) throw new Error("botocore's tree came back truncated");

// The newest version of each service: its version folders are dates, so the greatest sorts last.
const newest = new Map<string, string>();
for (const { path } of tree.tree) {
  const m = /^botocore\/data\/([^/]+)\/([^/]+)\/service-2\.json$/.exec(path);
  if (m && (newest.get(m[1]!) ?? "") < m[2]!) newest.set(m[1]!, m[2]!);
}

type Meta = {
  endpointPrefix?: string;
  signingName?: string;
  protocol?: string;
  protocols?: string[];
  targetPrefix?: string;
  jsonVersion?: string;
  serviceId?: string;
  serviceFullName?: string;
};

/** The `metadata` object at the head of a model, cut out of the first bytes of the file by matching its braces. */
function metadata(head: string, name: string): Meta {
  const at = head.indexOf('"metadata"');
  const open = head.indexOf("{", at);
  if (at < 0 || open < 0) throw new Error(`${name}: no metadata in the head of the file`);
  let depth = 0;
  for (let i = open; i < head.length; i++) {
    if (head[i] === "{") depth++;
    else if (head[i] === "}" && --depth === 0) return JSON.parse(head.slice(open, i + 1)) as Meta;
  }
  throw new Error(`${name}: the metadata does not end in the first ${head.length} bytes`);
}

async function one(name: string, version: string): Promise<string> {
  const url = `https://raw.githubusercontent.com/boto/botocore/${commit}/botocore/data/${name}/${version}/service-2.json`;
  for (let attempt = 1; ; attempt++) {
    const r = await fetch(url, { headers: { Range: "bytes=0-8191", "Accept-Encoding": "identity" } });
    if (r.ok) {
      const m = metadata(await r.text(), name);
      const protocols = m.protocols ?? (m.protocol ? [m.protocol] : []);
      const fields = [
        m.signingName ?? m.endpointPrefix ?? name,
        m.endpointPrefix ?? "",
        protocols.join(","),
        m.targetPrefix ?? "",
        m.jsonVersion ?? "",
        m.serviceId ?? "",
        m.serviceFullName ?? "",
      ];
      if (fields.some((f) => /[\t\n]/.test(f))) throw new Error(`${name}: a tab or a newline in a name`);
      return fields.join("\t");
    }
    if (attempt === 4) throw new Error(`${name}: ${r.status} from ${url}`);
    await Bun.sleep(500 * attempt);
  }
}

const names = [...newest.keys()].sort();
const lines: string[] = [];
// Eight at a time: polite to the server, and done in under a minute.
for (let i = 0; i < names.length; i += 8) {
  lines.push(...(await Promise.all(names.slice(i, i + 8).map((n) => one(n, newest.get(n)!)))));
}
lines.sort();
const header = [
  `# AWS services by the names a request carries: from the metadata of each service's newest model in botocore at ${commit}.`,
  "# Written by `bun tools/models/services.ts`; read by `cargo xtask codegen`. Do not edit by hand.",
  "# signing name\tendpoint prefix\tprotocols\tJSON target prefix\tJSON version\tservice id\tfull name",
];
await Bun.write(OUT, [...header, ...lines, ""].join("\n"));
console.log(`${lines.length} services from botocore ${commit} -> ${OUT}`);
