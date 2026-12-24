// doze-cloud's macOS file: the aws module's program, by the commands modules-release.yml's `build` job ran on GitHub's
// macOS runner until 2026-12-24, in their order and with their flags. The workflow's `package` job makes the archive of
// it, as it does for Linux.
import { copyFileSync, readFileSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import type { Recipe } from "./rules";

const FILE = "doze-module-aws-aarch64-apple-darwin";
const TESTS = "the module's tests, acceptance included";
const SAYS = "it runs, and says its version";

export const recipe: Recipe = {
  repository: "doze-dev/doze-cloud",
  workflow: "modules-release.yml",
  module: "aws",
  version: (tag) => /^module\/aws\/v(\d+\.\d+\.\d+)$/.exec(tag)?.[1],
  tag: (v) => `module/aws/v${v}`,
  treeVersion: () => "0.0.0", // the version is the tag's alone
  files: () => [FILE],
  checks: [TESTS, SAYS],
  programs: (dir) => [{ name: FILE, bytes: readFileSync(join(dir, FILE)), newestMacos: "11.0" }],
  env: { RUSTFLAGS: "-D warnings", CARGO_INCREMENTAL: "0", DOZE_ACCEPTANCE: "1" },
  targets: [],

  async build(b) {
    // The boot test drives the module with the real aws CLI: this Mac's, and nothing else of its Homebrew.
    const aws = Bun.which("aws");
    if (!aws) throw new Error("the module's tests need the aws CLI: brew install awscli");
    symlinkSync(aws, join(b.dir("bin"), "aws"));
    await b.check(TESTS, () =>
      b.run(["cargo", "test", "--locked", "-p", "doze-aws", "--bins", "--test", "module_boot", "--no-fail-fast", "--", "--nocapture"], { PATH: `${b.dir("bin")}:${b.env.PATH}` }),
    );
    await b.run(["cargo", "build", "--locked", "--profile", "release-aws", "-p", "doze-aws"], { DOZE_AWS_VERSION: b.version });
    copyFileSync(join(b.src, "target/release-aws/doze-aws"), join(b.out, FILE));
    await b.check(SAYS, () => {
      const said = b.read([join(b.out, FILE), "--version"]);
      if (!said.split(/\s+/).includes(b.version)) throw new Error(`--version says '${said}', not ${b.version}`);
    });
  },
};
