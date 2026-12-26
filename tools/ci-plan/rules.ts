// What a changed file means for CI. A file inside a crate's folder changes that crate (and so every crate that depends on
// it). Everything else is decided here, and a path no rule names runs everything: a new top-level folder is never
// silently skipped.

/** Paths that change how everything builds or is checked: any of them runs the whole CI. */
export const EVERYTHING: RegExp[] = [
  /^\.github\//, // the workflows and their scripts
  /^xtask\//, // gates, codegen's driver, lint-size, fuzz-check, weight and its limits
  /^tools\/ci-plan\//, // the planner itself
  /^Cargo\.toml$/, // members, lints, profiles, the SDK's tag
  /^Cargo\.lock$/,
  /^rust-toolchain\.toml$/,
  /^deny\.toml$/,
  /^clippy\.toml$/,
  /^rustfmt\.toml$/,
  /^\.cargo\//,
  /^\.gitattributes$/, // line endings of the console sources and the bundle, which the tests compare byte for byte
];

/** Paths no build, test or check reads: docs, notes, and what a person runs by hand. */
export const INERT: RegExp[] = [
  /^docs\/(?!aws\/compatibility-notes\.toml$)/, // but the notes' held keys, which aws-gateway embeds (EXTRA)
  /^[^/]+\.md$/, // README.md, SECURITY.md, AGENTS.md, CLAUDE.md
  /^LICENSE$/,
  /^NOTICE$/,
  /^\.gitignore$/,
  /^justfile$/, // a person's shortcuts; CI never runs `just`
  /^\.prototools$/, // pins `just` only
  /^models\/[^/]+\.md$/, // where the models came from; the generator and the tests read the .json files only
  /^conformance\//, // the boto3 suite and its recordings: `cargo xtask conformance`, run by hand against a server
  /^packaging\//, // what a release packs: modules-release.yml, a dry run included, is their check
  /^tools\/release-mac\//, // the macOS release's scripts: check.sh runs their tests on every change
  // Recorders, the parity and compatibility reports, and generators, all run by hand (bun).
  /^tools\/(aws-parity|aws-rec|compat|conformance|models)\//,
  /^tools\/(gen-tz-rules|loop-probe)\.ts$/,
];

/** What the generated crates are made from: `cargo xtask codegen` writes every `aws-model-*` crate from the models and
 * the generator (its overlays are inside its folder). A change to either counts as a change to every generated crate, so
 * `codegen --check` runs (check.sh) and so does everything that depends on a model. */
export const GENERATORS: RegExp[] = [/^models\/[^/]+\.json$/, /^codegen\//];
/** The crates `cargo xtask codegen` writes. */
export const GENERATED = /^aws-model-/;

/** Files outside a crate's folder that a crate's own tests read, or that one job's step reads. Such a change retests the
 * named crates alone (nothing that depends on them is built from these files) and runs the named jobs.
 * `bun tools/ci-plan/guard.ts` fails when a crate starts reading a path outside its folder that no line here covers. */
export const EXTRA: { path: RegExp; members: string[]; jobs: string[]; why: string }[] = [
  {
    path: /^console\//,
    members: ["aws-console"],
    jobs: ["console-check", "console-e2e"],
    why: "the console's sources: the console jobs build and test them, and aws-console's tests hash them against the committed bundle and compare the API's types",
  },
  { path: /^models\//, members: ["aws-modelcheck"], jobs: [], why: "aws-modelcheck's tests read the models to hold the generated tables to them" },
  { path: /^codegen\/overlays\//, members: ["aws-modelcheck"], jobs: [], why: "aws-modelcheck's tests add the members an overlay declares to the model's" },
  {
    path: /^models\/aws-services\.tsv$/,
    members: ["aws-gateway", "codegen"],
    jobs: [],
    why: "codegen writes aws-gateway's table of the AWS services it does not run from it: aws-gateway is retested, and naming codegen makes check.sh run codegen --check",
  },
  { path: /^\.githooks\//, members: ["xtask"], jobs: [], why: "xtask's test runs the hooks' shell test" },
  {
    path: /^docs\/aws\/compatibility-notes\.toml$/,
    members: ["aws-gateway", "doze-cloud"],
    jobs: [],
    why: "aws-gateway's build script embeds its refuse, held_as and held_key keys; doze-cloud's tests check the refused names",
  },
];
