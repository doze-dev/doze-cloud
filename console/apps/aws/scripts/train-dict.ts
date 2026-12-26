// bun scripts/train-dict.ts (by hand): trains the zstd dictionary the bundle's text files are packed against
// (crates/aws-console/web-dist/zstd.dict, committed) from the text files now in web-dist, with the zstd command (`brew install
// zstd`, `apt install zstd`). The build only reads the committed dictionary, so it needs no zstd command and writes the same
// bytes on every machine. A dictionary trained on an older bundle still works, a little less well; retrain when the console
// has changed much, then `bun run build` again and commit both. The text was 1.25 MB as gzip and 1.03 MB with the dictionary.
import { mkdtempSync, readdirSync, rmSync, statSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, sep } from "node:path";
/** The kinds embed.ts packs (its TYPES marked text). */
const TEXT = new Set(["html", "js", "css", "svg", "json", "txt"]);

/** The dictionary's size: 64 KiB was the smallest total (dictionary plus files) of 64, 110, 256 and 512 KiB on 2026-12-10. */
const SIZE = 65536;

const app = join(import.meta.dir, "..");
const dist = join(app, "../../../crates/aws-console/web-dist");
const out = join(dist, "zstd.dict");

function walk(dir: string, found: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path, found);
    else found.push(path);
  }
  return found;
}

const samples = walk(dist).filter((p) => TEXT.has(p.split(".").pop() ?? "") && !p.endsWith("source-hash.txt"));
if (samples.length === 0) {
  console.error("train-dict: no text files in web-dist; run `bun run build` first");
  process.exit(1);
}
// Flat copies with stable names: zstd reads the samples in the order given.
const tmp = mkdtempSync(join(tmpdir(), "console-dict-"));
const names = samples
  .map((p) => relative(dist, p).split(sep).join("_"))
  .sort();
for (const p of samples) writeFileSync(join(tmp, relative(dist, p).split(sep).join("_")), readFileSync(p));
const run = Bun.spawnSync(["zstd", "-q", "-f", "--train", ...names.map((n) => join(tmp, n)), "-o", out, `--maxdict=${SIZE}`], {
  stdout: "inherit",
  stderr: "inherit",
});
rmSync(tmp, { recursive: true, force: true });
if (run.exitCode !== 0) process.exit(run.exitCode ?? 1);
console.log(`train-dict: ${relative(app, out)}, ${statSync(out).size} B from ${samples.length} files`);
