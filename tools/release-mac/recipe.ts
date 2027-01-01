// doze-cloud's macOS files: the aws module's program and the standalone one, by the commands modules-release.yml's `build` job ran on GitHub's
// macOS runner until 2026-12-24, in their order and with their flags. The workflow's `package` and
// `standalone` jobs make the archives of them, as they do for Linux.
import { copyFileSync, readFileSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import type { Recipe } from "./rules";

const MODULE = "doze-module-aws-aarch64-apple-darwin";
const STANDALONE = "doze-cloud-aarch64-apple-darwin";
/** What each is signed as: fixed, so that macOS knows a program over its versions. */
const IDENTIFIERS = { [MODULE]: "dev.doze.cloud.module", [STANDALONE]: "dev.doze.cloud" };
const TESTS = "the module's tests, acceptance included";
const SAYS = "both programs run, and say their version";
const SMOKE = "the standalone program starts, answers the aws CLI, serves its console, and keeps its data";

export const recipe: Recipe = {
  repository: "doze-dev/doze-cloud",
  workflow: "modules-release.yml",
  team: "Z9AK4CUVYU",
  module: "aws",
  version: (tag) => /^module\/aws\/v(\d+\.\d+\.\d+)$/.exec(tag)?.[1],
  tag: (v) => `module/aws/v${v}`,
  treeVersion: () => "0.0.0", // the version is the tag's alone
  files: () => [MODULE, STANDALONE],
  checks: [TESTS, SAYS, SMOKE],
  programs: (dir) => [MODULE, STANDALONE].map((name) => ({ name, bytes: readFileSync(join(dir, name)), newestMacos: "11.0", identifier: IDENTIFIERS[name] })),
  env: { RUSTFLAGS: "-D warnings", CARGO_INCREMENTAL: "0", DOZE_ACCEPTANCE: "1" },
  targets: [],

  async build(b) {
    // The boot test drives the module with the real aws CLI: this Mac's, and nothing else of its Homebrew.
    const aws = Bun.which("aws");
    if (!aws) throw new Error("the module's tests need the aws CLI: brew install awscli");
    symlinkSync(aws, join(b.dir("bin"), "aws"));
    const PATH = `${b.dir("bin")}:${b.env.PATH}`;
    const version = { DOZE_CLOUD_VERSION: b.version };
    const built = join(b.src, "target/release-aws/doze-cloud");
    await b.check(TESTS, () =>
      b.run(["cargo", "test", "--locked", "-p", "doze-cloud", "--bins", "--test", "module_boot", "--no-fail-fast", "--", "--nocapture"], { PATH }),
    );
    await b.run(["cargo", "build", "--locked", "--profile", "release-aws", "-p", "doze-cloud"], version);
    copyFileSync(built, join(b.out, MODULE));
    // The standalone build, after the module's is copied away: they share target/release-aws/doze-cloud.
    await b.run(["cargo", "build", "--locked", "--profile", "release-aws", "-p", "doze-cloud", "--no-default-features"], version);
    copyFileSync(built, join(b.out, STANDALONE));
    for (const f of [MODULE, STANDALONE]) b.sign(join(b.out, f), IDENTIFIERS[f]);
    await b.check(SAYS, () => {
      for (const f of [MODULE, STANDALONE]) {
        const said = b.read([join(b.out, f), "--version"]).split("\n")[0];
        if (said !== `doze-cloud ${b.version}`) throw new Error(`${f} --version says '${said}', not 'doze-cloud ${b.version}'`);
      }
    });
    await b.check(SMOKE, () => b.run(["packaging/aws/smoke.sh", join(b.out, STANDALONE), b.version], { PATH }));
  },
};
