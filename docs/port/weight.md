# Weight

Split from doze-dev/doze's docs/port/weight.md at the repository split (2026-12). The sections about aws continue
here. Sections that also cover kafka or the core are copied whole, so some of their paragraphs are about doze-kafka or
doze; kafka's history is in doze-dev/doze-broker's docs/port/weight.md and the core's in doze-dev/doze's.

Weight is a feature. Numbers may only rise with a written reason below. They are measured on
darwin/arm64 with `cargo build --release` and compared with the Go build.

| | Go doze-kafka (4081fa6) | Rust (Phase 3, f7fcf18 and after) |
|---|---|---|
| Binary (release, stripped) | 28,415,122 B | 3,386,544 B (3,099,968 B before classic groups) |
| Crates / modules linked | 422 Go modules | 106 unique packages in `cargo tree` (7 ours; many are macro and build-time only; `rlimit` and `getrandom` added since Phase 3) |
| Idle RSS, empty broker | 26.8 MB, 12 threads | 4.4 MB, 3 threads |
| Ready, fresh data directory | 25 ms | 55 ms (the first start makes and flushes the metadata database) |
| Restart with 3,000 partitions | 33 ms, 25 MB | 32 ms, 4.3 MB |
| 300 topics x 10 partitions: create | 4.8 s | 2.7 s (both are flush-bound) |
| ... then ListOffsets for all 3,000 | 174 ms | 58 ms |
| ... resident, descriptors | 33.6 MB, 17 | 7.7 MB, 16 |
| 200k x 1000 B random records, 3 partitions, acks=1, produce / consume | 1.26M / 1.88M records/s | 1.81M / 2.07M records/s |
| same, acks=all (flush per group) | 130k records/s | 176k records/s |
| Resident after that load | 47 MB | 23 MB with the frame pool (200 MB before it; see below) |

Measured 2026-11-08 on an M5 Max, darwin/arm64, release builds, the broker and a franz-go client on loopback (so the
client shares the machine and the rates are a comparison, not a benchmark). Scripts were throwaway; the method is in
the PLAN log. Rust: `--worker-threads 2` (the default), `--max-open-partitions 512` (the default).

**Resident memory after a heavy produce, and the frame pool (2026-11-09).** Before the pool, producing 200 MB in
requests of about 1 MiB left the Rust broker at 200 MB resident on macOS and then it stopped growing. `vmmap` showed
freed memory the allocator keeps ("Malloc Large (empty)"); the live heap was 253 KB. Each request was read into a
buffer of its own and macOS's allocator caches freed large blocks instead of returning them. Linux (glibc) returned them
at once: 43 MB.

What was tried, on the same 200k x 1000 B load:

| | macOS after load | Linux after load | Cost |
|---|---|---|---|
| system allocator, no pool | 200 MB | 43 MB | none |
| jemalloc / mimalloc as `#[global_allocator]` | 43 MB | not needed | a C dependency, a build step |
| **pool of kept frame buffers (kafka-server/src/pool.rs)** | **22 to 24 MB** (acks=1 and acks=all) | 38 MB (peak 48) | 119 lines, no dependency, no unsafe |

Throughput is unchanged (acks=1 1.66M to 1.83M records/s against 1.62M to 1.72M; acks=all 172k either way). The pool
is the `Bytes::from_owner` shape: a frame of 64 KiB to 16 MiB is read straight into a `Vec` taken from a shelf for its
size class (powers of two), travels as `Bytes`, and goes back to the shelf when the last copy is dropped. The shelves
hold at most 16 buffers per class and 64 MiB in all, so the broker's worst resident cost is that plus what is in flight.
Frames over 16 MiB are read in chunks as before, so a peer's claimed length is not allocated before it sends the bytes.
No published crate fit: zeropool's buffer borrows its pool and cannot be `'static` (needed for `from_owner`), and
buffer-pool pulls in a heavy dependency (survey in the PLAN log).

What the numbers are not: a durability comparison. The Rust broker flushes metadata once per commit; the Go broker's
metadata store flushes twice. Both flush partitions per group of acks=all producers.

## Phase 9, slice 9a (the console in the default build), measured 2026-11-12, release

The owner decided (D1, 2026-11-12) that the console is in the default build and that the size gate rises by about 1 MB with headroom. The measured cost is larger
than the estimate in `phase9.md` (0.8 to 0.95 MB on Linux), so the gate rises by more than the owner's 1 MB, and the reason is here.

| Build | darwin arm64 (this Mac) | Linux aarch64 glibc (the `doze-ubuntu` Lima VM, native build) |
|---|---|---|
| lean (`--no-default-features`, what Phase 8 closed on) | 4,301,232 B, 122 packages, idle 5,008 KB | 4,660,632 B, 122 packages, idle 5,236 KB, 3 threads |
| default (the console) | 5,521,456 B, 150 packages, idle 5,936 KB (7,184 KB after two page loads) | 5,971,376 B, 150 packages, idle 6,532 KB, 3 threads |
| the console's step | +1,220,224 B (+28%), +28 packages | +1,310,744 B (+28%), +28 packages |

Where the megabyte goes is only partly measured: the embedded assets (CSS, two fonts, the script) are about 140 KB (the agent's count); the HTTP stack was measured by the research at +309 KB and 25 packages (darwin); the rest, about 0.7 MB, is the pages' markup built in code, the backend, the probe, the stream and `ConsoleView`, and was not split further (a `cargo bloat` pass is a task for the first slice that adds a lot of pages). The estimate had the pages and recorder as 100 to 200 KB and 80 KB; the pages are larger than that, and nine more slices of pages follow.

There is no x86_64 machine here and no CI has run, so the ubuntu x86_64 figure is an **estimate from two measurements that agree**: the darwin figure times the
ratio measured at the close of Phase 7 (4,899,328 B on ubuntu x86_64 over 4,029,504 B on darwin, 1.216) gives 6.71 MB for the default build and 5.23 MB for the lean
one; the Linux VM figure times about 1.12 (x86_64 code against aarch64: the lean build gives 4.66 x 1.12 = 5.22 MB, which agrees with the first) gives 6.69 MB. So the
Phase 8 close, which was thought to be at the edge of the old 5.15 MB gate, was already over it by these numbers (5.23 MB); that gate was never exercised.

**Limits set in `ci.yml`** (the measured estimate plus about 5%; the first CI run replaces the estimate with a measurement and this paragraph is then rewritten):

| Job | Binary | Packages | Idle RSS |
|---|---|---|---|
| `weight` (default, with the console) | **9 MB** (was 5.15; see below) | **154** (was 126) | 8 MB (unchanged; 6.5 MB measured in the VM) |
| `weight-lean` (new; `--no-default-features`, and the console must not appear in its tree) | 5.5 MB | 126 | 8 MB |
| `weight-tls` (default plus `tls`) | 10 MB (was 6.1; see below) | 165 (was 137) | 8 MB |

So the rise is about **+1.55 MB on the default gate** (5.15 to 7.1 MB, of which about 0.08 MB is the old gate having been under the Phase 8 close and 1.3 to 1.5 MB is
the console), not the 1 MB the owner allowed; the owner is told. If that is too much, the levers are: drop the two fonts for a system stack (-100 KB, D12: the pixel
check then differs everywhere), compile the page code smaller (`opt-level = "s"` for `kafka-console` only: not measured), or split a slice. The idle memory limit
holds with room (6.5 MB with the console on Linux, 7.2 MB on macOS after two page loads).

**The owner's decision on the size (2026-11-12, after the numbers above):** 1.55 MB is fine, "even 2 MB is fine", and "anything less than 10 MB is fine". So the limits above were raised before any CI run: the default build to **9 MB** (the estimate of 6.7 MB plus 2 MB, 2.3 MB of room for the eight slices of pages still to come) and the TLS build to **10 MB**, the owner's ceiling. The lean build (5.5 MB), the package limits (154, 126, 165) and the idle memory limit (8 MB) are unchanged: the owner spoke about size, not about packages or memory. The rule stands: a slice that moves a number writes the reason here, and the 9 MB is for the pages, not for a dependency that could be avoided. The first CI run still replaces the estimate with a measurement.

**After A1, the shared kit extracted (2026-11-12, darwin/arm64, release, branch `aws`):** binary 4,030,448 B (+944 B over the Phase 7
close above), 112 lines in the CI count (107 plus `doze-fs`, `doze-store` and `doze-runtime`, and two `(*)` repeat lines for `redb` and
`postcard`, which the `sort -u` count includes; the real new packages are our three), idle RSS 4,816 to 4,880 KB over three runs (4,816 at
Phase 7). Under the CI limits (115, 5.15 MB, 8 MB). Kafka now links `doze-store` and the lock from `doze-runtime`; it does not link
`Lazy` or `Expiring`. `cargo xtask weight` now measures this.

**The model layer (2026-11-12, A2, darwin/arm64, release, thin LTO):** a binary that links all 18 generated models and the JSON decoder and uses each (`cargo build --release -p aws-modelcheck --example everything`) is 1,186,144 B (1.13 MiB); an empty Rust binary of the same settings is 0.33 MiB. The ceiling for the model layer is 1.25 MiB; the whole-binary budget (PLAN.md "Targets") is re-based at A5.

**doze-aws, first measurement (2026-11-12, darwin/arm64, release, thin LTO):** the binary with the gateway, the wire layer, SigV4, the JSON protocol and SQS is 1,713,536 B (1.63 MiB), 104 lines in the CI package count, idle 3,056 KB resident on one thread. The Go edition: about 22 to 24 MB stripped and 31.4 MB idle. S6 predicted idle under 6 MiB. The Linux limits (2.6 MB, 110, 6 MB) are macOS times the 1.45 the Kafka binary shows between the two, plus 5%, and are re-based from the first Linux CI run.

**doze-aws with all of SQS (2026-11-12, darwin/arm64, release, thin LTO):** 1,914,240 B (1.83 MiB), 109 lines in the CI package count, idle 3,072 KB. Over the tracer bullet: +200 KB, mostly `serde_json` for the policy documents, which the IAM evaluator needs too.

**doze-aws with SQS on disk (2026-11-12, darwin/arm64, release, thin LTO): 2,687,088 B (2.56 MiB), 118 packages, idle 3,120 KB.** Before SQS kept its state on disk the binary was 1,914,240 B and 109 packages, so the database costs 0.74 MiB and 9 packages (`redb` is 507 KiB of the text; `serde_derive` and its macro crates are most of the packages and are not in the binary). Every service after SQS shares this cost, which is why it is paid once here and not per service. The Linux limits became 3,700,000 B and 120 packages (macOS size times 1.3 plus 5%, re-based from the first Linux run); the idle limit stays 6 MiB, and the idle figure did not move (3.0 to 3.1 MB). The idle reap (`--idle-secs`, 300 by default) closes the database after five quiet minutes; resident memory did not fall in a short test because the allocator keeps its pages, and 4.7 MB busy is the whole process.

**doze-aws with SQS and SSM Parameter Store (2026-11-12, darwin/arm64, release, thin LTO): 3,086,160 B (2.94 MiB), 139 packages, idle 3,232 KB.** Over SQS alone (2,687,088 B, 118 packages): +399 KB and +21 packages. The packages are AES-GCM and the RustCrypto trait crates under it (`SecureString` is sealed with AES-256-GCM; KMS needs the same set, so it is paid once), `regex-lite` (`AllowedPattern`; the model validation already used it, but only in the generated crates that were linked) and the SSM model's packed tables (SSM has 146 operations; the refused fleet half is in the tables because the gateway needs them to route and to name the operation it refuses). The 399 KB was not split between those three. The Linux limits became 4,250,000 B and 142 packages (macOS size times 1.3 plus 5%); idle stays 6 MiB (3,232 KB measured). The idle limit is unaffected: the parameter store opens nothing until its first request.

**doze-aws with Secrets Manager too (2026-11-12, darwin/arm64, release, thin LTO): 3,320,864 B (3.17 MiB), 143 packages, idle 3,152 KB.** Over SSM: +234 KB and +4 packages (`aws-secrets`, `aws-seal`, the model crate, and the lines `sort -u` counts twice). It adds no dependency of its own: sealing is the AES-GCM already paid for in SSM. The Linux limits became 4,550,000 B and 147 packages (macOS size times 1.3 plus 5%).

**doze-aws with KMS too (2026-11-12, darwin/arm64, release, thin LTO): 3,858,704 B (3.68 MiB), 183 packages, idle about 3.2 MB.** Over Secrets Manager: +538 KB and +40 packages. The packages are the RustCrypto elliptic-curve stack for ECDSA on four curves (`p256`, `p384`, `p521`, `k256`, with `elliptic-curve`, `ecdsa`, `primeorder`, `primefield`, `crypto-bigint`-class crates under them), `ed25519-dalek`, `hmac`, and the KMS model's tables. The 538 KB was not split between those. **Not yet in it: RSA** (`rsa` is a release candidate and big, and RSA key specs are refused by name until it is added and measured). The Linux limits became 5,300,000 B and 188 packages (macOS size times 1.3 plus 5%). The whole of A6 so far (SSM, Secrets Manager, KMS) takes the binary from 2.69 MB (SQS alone) to 3.86 MB.

**KMS grants and data key pairs (2026-11-12): 3,910,144 B (+51 KB), 183 packages (none added).** The Linux byte limit became 5,400,000 B (macOS size times 1.3 plus 5%).

**After merging `aws` into `main` (2026-11-12, darwin/arm64, release):** doze-kafka default build 5,522,560 B, 155 lines in the package count, idle 6,192 KB. The main branch's own limit was 154 (150 for the console build plus 4); the shared kit from A1 (`doze-fs`, `doze-store`, `doze-runtime`, and the lines `sort -u` counts twice for `redb` and `postcard`) is the one line over. The package limit became 159 (the measured 155 plus 4); the byte limit stays the owner's 9 MB ceiling. The lean and TLS CI jobs keep their inline limits and were not re-measured here.

**KMS RSA keys and key import (2026-11-12, darwin/arm64, release, thin LTO): 4,378,880 B (4.18 MiB), 192 packages, idle 3.3 MB.** Over grants and key pairs (3,910,144 B, 183): +469 KB and +9 packages (`rsa` 0.10.0-rc.22 and the `crypto-bigint` stack it uses, `sha1`, `aes-kw`, `getrandom`'s system RNG adapter). Linux limits 6,000,000 B and 197 packages (macOS size times 1.3 plus 5%). All of A6 together: SQS alone was 2.69 MB; SQS, SSM, Secrets Manager and KMS with RSA and import are 4.38 MB.

**doze-aws with the peer bus and KMS-backed sealing (2026-11-12, darwin/arm64, release, thin LTO): 4,447,712 B (4.24 MiB), 194 packages, idle 3.3 MB.** Over RSA and import (4,378,880 B, 192): +69 KB and +2 packages (`aws-peers`, and base64 in `aws-core`); SSM and Secrets Manager lost their own sealing key and took `aws-peers` instead. Linux limits 6,100,000 B and 199 packages. `ring` is a dev-dependency of `aws-kms` only (the cross-check tests) and is not in the binary.
**Phase 9, slice 9i (DescribeCluster and client telemetry, 2026-11-12, darwin/arm64, release, thin LTO):** the default build is 6,127,920 B against 6,111,040 B for the same tree without the slice (measured side by side, `git checkout` of the commit before it): **+16,880 B (+0.28%)**, 155 lines in the package count both ways (`crc32c` was already in the tree through `kafka-wire`; `kafka-broker` now names it), idle RSS 6,112 to 6,144 KB over three runs against 6,112 to 6,176 KB (3 threads both): no change within noise, as the store allocates nothing until a client first asks. The 9b figures quoted in the slice briefs (5,773,712 B and 5,841,520 B) are of the two branches before they were merged; the merged tree at the start of 9i was already 6,111,040 B. The step is the three handlers, the gate, and the bounded-inflation reader that already existed for Produce (`inflates_within` adds a loop over it).
**Phase 9, slice 9h (Settings and Access, 2026-11-12, darwin/arm64, release, thin LTO):** the default build is 6,965,712 B against 6,681,184 B for the tree it was cut from (main at f991059d, built side by side in a second worktree): **+284,528 B (+4.3%)**, 156 lines in the package count both ways (no dependency added), idle RSS 6,256 to 6,448 KB over three runs against 6,080 to 6,192 KB (3 threads both): about +0.2 MB, the pages' own text and tables being touched at start. The step is eight boards (two pages of many sections and three dialogs), their view-models, `ConsoleView::{access, intervals, data_size}`, the flags table made from clap's own list in the binary (38 flags with their groups), the ACL words and a second set of fixtures behind the `examples` feature (not in the release build). Weight on the Settings page itself is read where the platform lets the process read it (Linux for resident memory); the limits it names (9 MB, 8 MB) are the ones above, held by a test.

**Phase 9, integration of 9g and 9h with main (p9x, 2026-11-13, darwin/arm64, release, thin LTO):** the default build is 7,755,392 B (`cargo xtask weight`: 157 packages, idle 6,736 KB), against 6,983,504 B for main at 0b10acdb (before 9f, the UX pages and these two): **+771,888 B (+11%)** for 15 boards (Log, Producers and its transaction pages, Settings, Access), the survey and producers view in `kafka-broker`, the flags table in the binary, the wire dock and the recorder's names under the Log and Producers pages, and the three Settings sentences (9f and the UX pass are in the number too, so the step of this slice alone is smaller; it was not measured apart). No dependency was added (157 lines in the package count, as 9h alone). The owner's rule of 2026-11-13: weight is not a constraint for a couple of MB.

**UX foundation: the client stack (2026-11-12, darwin/arm64, release, thin LTO):** the default build is 7,198,672 B against 6,983,504 B before the pass: **+215,168 B**, 157 lines in the package count (no package added: htmx, idiomorph and Alpine are files of `assets/`, embedded with `include_bytes!`). The step is the asset bytes: the vendored script is 151,125 B (htmx 52,182, idiomorph 11,037, Alpine CSP 72,242, anchor 15,664), our two scripts are about 40 KB (`console.js` 511 lines, `components.js` 355), the stylesheet grew by the components and the drawer geometry; the console's whole served asset set is about 330 KB with the fonts (it was 140 KB), and the rest of the step is the `ui/components`, the region layer and the gallery-free page code. The gate is 9 MB and the owner's ceiling 10 MB; the owner lifted the 150 KB script budget the same day ("let's not cheap out for a couple of MBs"), so nothing here was trimmed for bytes except what had a quality reason (client-stack.md). Idle RSS was not re-measured (the assets are served from the binary's read-only data and not touched until requested).

## Phase 9, weight pass (2026-11-13), release, darwin/arm64 and the Linux aarch64 VM

**Why.** The default build had grown to 8,055,312 B on darwin (4.30 MB at the Phase 8 close, 5.5 then 7.2 MB with the console). By the two ratios used before
that is 9.8 MB (darwin times 1.216) or 9.6 MB (the VM times 1.12) on ubuntu x86_64, over the 9 MB gate and near the owner's ceiling of 10 MB. The pass found the waste
and took the free wins; no feature, font, board or library was dropped, and the security headers are as they were.

**Before and after** (same machine, `cargo build --release -p doze-kafka`, `-j 3`; the VM is `doze-ubuntu`, native aarch64 glibc build from a `git archive` of each tree):

| Build | darwin before | darwin after | VM before | VM after | Packages (VM) | Idle RSS (VM) |
|---|---|---|---|---|---|---|
| default (console) | 8,055,312 B | **5,797,328 B** (-2,257,984, -28%) | 8,592,928 B | **6,626,840 B** (-1,966,088, -23%) | 157 to 158 (the `flate2` line, see below) | 7,712 to 7,104 KB |
| lean (`--no-default-features`) | not taken | 3,917,008 B | 4,726,200 B | 4,398,512 B (-327,688) | 127 both | 5,440 to 5,236 KB |
| `tls` (default plus) | not taken | 6,592,016 B (+794,688 over default; 838,928 at 8e) | not taken | not taken | 169 on darwin (+11) | not taken |

**Estimate for ubuntu x86_64** (no machine here; both ratios as before): default 5,797,328 x 1.216 = **7.05 MB**, and 6,626,840 x 1.12 = **7.42 MB**; before the pass 9.80 and 9.62 MB.
Lean: 3,917,008 x 1.216 = 4.76 MB and 4,398,512 x 1.12 = 4.93 MB. `tls`: the default plus 0.9 MB (ring's x86_64 code, as in 8e) = 8.3 MB.

**Where the bytes were** (`cargo bloat --release --crates`, the build before the pass, `.text` 6.3 MiB of a 9.3 MiB unstripped file): `kafka_console` 1.5 MiB (23%), `std` 1.2 MiB (20%), `kafka_broker` 850 KiB,
`redb` 566 KiB, `axum` 287 KiB, `tokio` 217 KiB, `clap_builder` 192 KiB, `kafka_wire` 189 KiB, `regex_syntax` 122 KiB and `regex_automata` 90 KiB (the log filter), `doze_kafka` 112 KiB, `kafka_meta` 111 KiB,
`kafka_protocol` 103 KiB, `ruzstd` 82 KiB, `tracing_subscriber` 79 KiB, `hyper` 66 KiB. Outside `.text`: `__const` 826 KB, of which the embedded assets were 403 KB (the stylesheet 75, our scripts 86, vendored scripts 151, three fonts 91, the favicon).
After the pass: `kafka_console` 892 KiB, `std` 790 KiB, `kafka_broker` 687 KiB, `redb` 465 KiB, `axum` 189 KiB. The console's functions are about 940 of them, none above 30 KB (`settings_page` is the largest): the cost is spread, not one waste.
Checked and clean: no fixture or larder symbol is in the release binary (`nm`: none; everything under `cfg(any(test, feature = "examples"))` is out); `cargo tree -d` shows only build-time duplicates (`syn` 2 and 3 for the proc macros);
no dependency feature is on without a user (`serde_json` and `tracing-serde` are the `--log-format json` flag, `regex` is `EnvFilter`). `cargo llvm-lines` found no monomorphization hot spot (nothing above 0.3% of the lines).
`--gc-sections` is rustc's default on Linux and `-dead_strip` on macOS; unreferenced functions, derived `Debug` impls included, are removed by LTO, so a `Debug` gate would save nothing measurable and the workspace lint `missing_debug_implementations` asks for them anyway.

**The steps, darwin, each measured on its own** (the VM was built for the base and the final tree only):

| Step | Binary | Delta | Kept |
|---|---|---|---|
| base (main at f14d65ac: thin LTO, opt-level 3 everywhere) | 8,055,312 B | | |
| `lto = "fat"` alone | 7,521,232 B | -534,080 | yes |
| thin LTO plus `kafka-console` at opt-level "z" | 7,831,696 B | -223,616 | (shown for comparison) |
| fat LTO plus `kafka-console` at "z" | 6,241,072 B | -1,280,160 more | yes |
| ... plus the cold crates at "z": axum, axum-core, hyper, hyper-util, http, httparse, tower, matchit, clap, clap_builder, clap_lex, tracing-subscriber, regex-automata, regex-syntax | 6,011,920 B | -229,152 | yes |
| text assets embedded as gzip (`tools/assets-compress.ts`; 311 KB of text is 96 KB) | **5,797,328 B** | -214,592 | yes |

Settings tried and not kept: `kafka-console` at "s" (7,109,904 B under fat LTO, 8,575,344 B under thin: bigger than "z" by 0.9 MB and, under thin, bigger than 3), at 1 (8,998,032 B) and 2 (8,038,912 B); the `doze-kafka` crate itself at "z"
(+1.5 MB: the binary crate is where the generics of everything get instantiated; do not set it); `kafka-registry`, `serde_json`, `regex-lite`, `nu-ansi-term`, `tracing-serde` and `anyhow` at "z" (-16 KB together: not worth the lines).
The hot path stays at opt-level 3: `kafka-broker`, `kafka-wire`, `kafka-storage`, `kafka-meta`, `kafka-server`, `redb`, `tokio`, the codecs. `produce_bench` (one connection, 20,000 one-record Produce requests, in-memory broker, 7 rounds, best of the rounds) before and after:
no observer 28.9 us to 28.4 us per request, recorder installed 33.1 us to 29.1 us, recorder and a page open 29.5 us to 29.1 us (the machine was loaded both times, load 6 to 9; the figures say "no slowdown", not "faster").
`interop/run.sh` (sarama, franz-go, kafka-go, librdkafka, transactions, compaction, churn) passes on the final build.

**The assets.** The stylesheet and the nine scripts are `include_bytes!` of their `.gz` files (`assets/<name>.gz`, made by `bun tools/assets-compress.ts`, which also takes `--check`). gzip, not brotli: a browser offers `br` only over https and the
console is http on loopback (brotli at level 11 would be 11 to 13% smaller again, about 11 KB). The stylesheet is compressed with its `@asset:<font>` placeholders already replaced by the fonts' hashed names (the tool has the same FNV-1a
`fingerprint` as `assets.rs`), so nothing is rewritten or copied to the heap at start (the old code made a `Vec` copy of every asset: about 400 KB of heap, the reason idle fell too). A served file's hashed name is the fingerprint of the embedded bytes.
`static_file` answers `Content-Encoding: gzip` with those bytes to a client whose `Accept-Encoding` lists gzip (or `*`) with a quality above zero, and inflates them (flate2, which the broker links already) for any other, with its own ETag
(`"name.identity"`) and `Vary: Accept-Encoding`. Fonts (woff2) and the favicon are untouched. Tests: every `.gz` must inflate to exactly its source (so a stale one fails `cargo test -p kafka-console`, with the command to run in the message),
the manifest test maps `x.gz` to `x`, and `tests/headers.rs` covers accepted, refused (`gzip;q=0`), absent and `*`. The `shell.html` golden holds the hashed names and was regenerated (`DOZE_UPDATE_DESIGN=1`). After a change to a script or to the stylesheet:
`DOZE_UPDATE_DESIGN=1 cargo test -p kafka-console` (the stylesheet join), then `bun tools/assets-compress.ts`. The vendored scripts are the official minified builds (`dist/htmx.min.js`, `dist/idiomorph-ext.min.js`, `@alpinejs/csp` and `anchor` `dist/cdn.min.js`).
The CSS has 14 class selectors that nothing in `src/` or the scripts names (`tgl chk spark toast toast-wrap dbar d-compute d-observe d-infra svc-card tlmap lane recv address-row`): under gzip that is under 1 KB, and the files are the kit's, shared with boards the pixel gate reads, so they were left.

**The package count.** 158 lines on both darwin and the VM against 157 before: `kafka-console` now names `flate2` itself (it was a dev-dependency), which makes one more `(*)` repeat line in `cargo tree`; no package was added.
The `weight-lean` job's 126 was already one under the real count (127 in the VM, before and after) and is now 130; `weight-tls` was 165 for a default of 150 and is now 173 (158 + 11 + 4).

**The limits chosen** (the larger estimate plus about 5%, in `xtask/weight-limits.txt` and `ci.yml`; the first CI run replaces the estimates with measurements):

| Job | Was | Now | Estimate (x86_64) | Reason |
|---|---|---|---|---|
| `weight` default | 9,000,000 B, 159 packages, 8,192 KB | **7,800,000 B**, 161, 8,192 KB | 7.05 to 7.42 MB | 7.42 x 1.05 = 7.79; the old limit was the 6.7 MB estimate plus the owner's 2 MB, which the build had since spent |
| `weight-lean` | 5,500,000 B, 126 | **5,200,000 B**, 130 | 4.76 to 4.93 MB | 4.93 x 1.05; the package line was one short already |
| `weight-tls` | 10,000,000 B, 165 | **8,750,000 B**, 173 | about 8.3 MB | default estimate plus 0.9 MB, plus 5% |

The owner's ceiling of 10 MB stands: the default estimate is 2.6 MB under it, the tls one 1.7 MB.

**Levers not pulled, and what each costs.** (1) `EnvFilter` to `tracing_subscriber::filter::Targets` (no `env-filter` feature, so no regex): -233,008 B on darwin (5,797,328 to 5,564,320 B) and several packages
(`matchers`, `regex-automata`, `regex-syntax`), at the price of the span and field directives of `RUST_LOG` (`target[span{field=value}]=level`, regexes on values); plain `target=level,...` lists and `--log-level` keep working. Not applied: it narrows a documented input.
**Applied 2026-11-15** (owner's approval): -216,448 B on darwin (8,001,440 to 7,784,992 B on the one build) and 184 to 180 packages; span and field directives are refused at start with exit 2. See "The log filter without regex" below.
(2) `kafka-broker` at "z": -180,288 B (5,617,040 B), but it is the request handlers of the hot path. Not applied. (3) Brotli for the assets: about -11 KB, and only over https. (4) Dropping the two JetBrains Mono weights (-43 KB) or all three fonts for a system stack (-91 KB): a visible change (D12). None is needed to meet 9.0 MB.

**A side effect in the same profile.** `[profile.release]` is the workspace's, so `doze-aws` is also built with fat LTO: 3,897,792 B (4,447,712 B when last recorded), 194 packages, 3,232 KB idle. Its limit (6,100,000 B) is not touched here; it can be lowered by whoever owns that job.

## The React console, slice R5: the classic console removed (2026-11-13, branch `react-r5`)

The server-rendered console (maud pages, the route table, htmx, idiomorph, Alpine, the kit's stylesheet, its own copy of the fonts) is gone
from the crate; the React bundle is the only page layer. `maud` and `maud_macros` (and `proc-macro2-diagnostics` under them) left the tree,
and `tower` is no longer a direct dependency of the console (it stays in the tree through axum).

| darwin arm64, fat LTO | main before R5 | R5 |
|---|---|---|
| doze-kafka binary | 6,593,728 B | **5,945,008 B** (-648,720 B) |
| packages (`cargo xtask weight`) | 160 (R4's measurement) | **155** |
| idle | | 6,800 KB |

No limit moved (7,800,000 B, 161 packages): a person lowers them, with the first CI measurement.

**doze-aws with IAM, STS, the Query protocol and policy enforcement (2026-11-12, darwin/arm64, release, thin LTO): 5,097,200 B (4.86 MiB), 198 packages, idle 3,312 KB.** Over the peer bus (4,447,712 B, 194): +649 KB and +4 packages, in two steps. IAM and STS with the Query codec (4,963,664 B) cost +516 KB: the IAM model (180 operations) and the STS model, the form and XML codec, session signing (`hmac` was already in). Then the policy evaluator, the simulator, the authorizer and the per-service request descriptions cost +133 KB and no package (`aws-iam-policy`, `aws-peers` authz, and a small `authz.rs` in each service). The Linux byte limit became 7,000,000 B (macOS size times 1.3 plus 5% is 6,957,678); the package limit stays 203 and the idle limit 6 MiB. Idle did not move because nothing opens the IAM database until a request carries a key IAM could have issued: a caller with `test` or any other key IAM did not issue is the account root and is never looked up.

**Regions kept apart (2026-11-12, darwin/arm64, release): 5,114,720 B, 198 packages, idle unchanged.** +17 KB and no package over policy enforcement (`doze_runtime::Keyed`, the region check in `aws-auth`). The limits do not move.

**doze-aws with SNS (A8) (2026-11-12, darwin/arm64, release, thin LTO): 5,550,688 B (5.29 MiB), 201 packages, idle 3,328 KB.** +436 KB and +2 packages over regions kept apart (5,114,720 B, 198; the package count by `cargo tree` was 199 before SNS, so SNS adds the two, `aws-sns` and `aws-model-sns`). `sha2`, `tracing` and `aws-iam-policy` were already linked. Idle memory did not move: the SNS actor and its tables are made on the first request in a region. The limits stand (7,000,000 B, 203 packages): two packages of room.

**doze-aws with SNS and DynamoDB (2026-11-12, darwin/arm64, release, thin LTO): 6,253,904 B (5.96 MiB), 205 packages, idle 3,488 KB.** Measured alone over regions kept apart (5,114,720 B, 198): SNS +436 KB and +2 packages; DynamoDB +737 KB and +3 packages (`aws-dynamodb`, `aws-expr`, `aws-model-dynamodb`; no new third-party crate). The Linux limits became 8,600,000 B (macOS size times 1.3 plus 5% is 8,536,000) and 209 packages (205 plus 4). This is the first stage that moves the byte limit by more than a few hundred KB: at this rate the owner's 10 MB ceiling (9 MB CI default) is reached within two or three more services, so every later stage is measured against it before it is given room.

**doze-aws with SNS, DynamoDB and S3 (2026-11-12, darwin/arm64, release, thin LTO): 6,974,576 B (6.65 MiB), 209 packages, idle 3,632 KB.** S3 alone, measured by its stage: +722 KB and +4 packages (the REST-XML codec, the streaming path in the gateway, the S3 model tables; `bytes` is the only new dependency). The Linux limits became 8,800,000 B (macOS size times 1.2 plus 5%, the ratio doze-kafka's Linux build showed; the earlier times 1.3 would give 9.5 MB) and 213 packages. **This is 88% of the owner's 10 MB ceiling on the Linux scale, with Logs, Kinesis and CloudWatch (+1.2 MB measured alone), EventBridge, Lambda, Step Functions, API Gateway and CloudFormation still to come.** A size plan is needed before the next merge, not after.

**doze-aws on its own size-optimised profile (2026-11-13, darwin/arm64): 4,660,320 B (4.44 MiB), 209 packages, idle 3,520 KB.** The same code as the SNS, DynamoDB and S3 build (6,974,576 B under `release`) built with a new `[profile.release-aws]` (`opt-level = "s"`, fat LTO), which `cargo xtask weight` now uses for doze-aws; doze-kafka keeps `release`. That is 33% smaller (`opt-level = "z"` was 3,600,768 B, 48% smaller; not chosen, because only S3 transfer and one RSA key generation were timed). Measured speed: the 1 GiB S3 upload and download took 3.3 s and 0.4 s on all three builds, and the server's memory was the same or lower (peak 7.6 MiB against 8.6 MiB); RSA_4096 key generation is dominated by random prime search (0.17 to 0.67 s across runs of the same binary). The Linux limits became 5,900,000 B (macOS size times 1.2 plus 5%) and stay 213 packages and 6,144 KB. Chosen by the owner on 2026-11-13 so that the remaining stages (Logs, Kinesis and CloudWatch measured +1.2 MB under `release`, then EventBridge, Lambda, Step Functions, API Gateway and CloudFormation) fit under the 10 MB ceiling.

**doze-aws with Logs, Kinesis and CloudWatch (2026-11-13, darwin/arm64, release-aws profile): 5,371,872 B (5.12 MiB), 220 packages, idle 3,600 KB.** Over the 4,660,320 B / 209 packages of SNS, DynamoDB and S3 on the same profile: +711 KB and +11 packages (the three models’ tables, the three services, the CBOR codec and `flate2` with its pure-Rust backend: `flate2`, `miniz_oxide`, `adler2`, `crc32fast`, `simd-adler32`). The stage measured +1.2 MB alone under the `release` profile. Nothing runs until a request; the alarm timer is one task per region with a pending deadline. The Linux limits became 6,800,000 B (macOS size times 1.2 plus 5%) and 224 packages. The package count rose from 198 to 220 in one round of four stages: it is now the number that moves fastest, and each new third-party package must be named in its stage note.

**doze-aws after the Go-parity round (2026-11-13, darwin/arm64, release-aws): 5,438,064 B (5.19 MiB), 220 packages, idle 3,632 KB.** Over the 5,371,872 B of Logs, Kinesis and CloudWatch: +66 KB and no package. IAM `GetAccountAuthorizationDetails` and `AssumeRoot`, Kinesis resharding and account settings, and S3 Object Lock and policy status together cost 66 KB. The limits stand (6,800,000 B, 224 packages).

**doze-aws with EventBridge (2026-11-13, darwin/arm64, release-aws): 5,785,936 B (5.52 MiB), 224 packages, idle 3,728 KB.** Over the 5,438,064 B / 220 packages of the Go-parity round: +348 KB and +4 packages, all first party (`aws-eventbridge`, `aws-cron`, `aws-model-eventbridge`; the tool counts one more). Nothing runs until a request; the schedule timer is one task per region with a pending deadline. The Linux limits became 7,300,000 B (macOS size times 1.2 plus 5%) and 232 packages (the old limit of 224 was met exactly). Next come Lambda (with the REST-JSON codec) and Step Functions; every new third-party package must be named in its stage note.

**doze-aws with Lambda (2026-11-13, release-aws): 6,500,256 B (6.20 MiB) on darwin/arm64, 233 packages, idle 3,920 KB; 8,206,736 B on x86_64 Linux (musl).** Over EventBridge (5,785,936 B / 224): +714 KB and +9 packages, all first party (`aws-lambda`, and the REST-JSON codec in `aws-wire`). **The first real Linux measurement:** the same commit cross-built with `cargo build --profile release-aws -p doze-aws --target x86_64-unknown-linux-musl` is 1.26 times the macOS size; the 1.2 used since the first size limits was doze-kafka’s ratio, and a stage agent’s 1.45 was an estimate. The CI job builds glibc (dynamic), which is a little smaller than musl, so the musl figure is the safe side. The Linux limits became 8,600,000 B (the musl size plus 5%) and 240 packages. That is 86% of the owner’s 10 MB ceiling and well past his 9 MB CI default, with Step Functions, API Gateway and CloudFormation still to come. The next lever is `opt-level = "z"` on the `release-aws` profile, which measured 77% of the `"s"` size on 2026-11-13 (3.60 MB against 4.66 MB at that time); it is to be taken before the limit moves again. Candidates to trim after that: the embedded Node and Ruby runtime clients and the model tables of the refused operations.

**doze-aws at `opt-level = "z"` (2026-11-13, release-aws): 4,867,344 B (4.64 MiB) on darwin/arm64, 233 packages, idle 4,400 KB; 7,481,552 B on x86_64 Linux (musl).** The same code at `"s"` was 6,500,256 B, 233 packages and 3,920 KB idle on macOS and 8,206,736 B on Linux. `"z"` took 25% off macOS and only 9% off Linux: of the Linux binary, `.text` is 5.1 MB, `.rodata` 1.0 MB, `.eh_frame` 0.8 MB (plus 0.1 MB of index), `.rela.dyn` 0.17 MB. The Linux limits are 7,900,000 B (the musl size plus 5%) and 240 packages. Cost of `"z"`: server CPU 30 to 60% higher per request (0.2 to 0.7 ms), idle memory +0.4 MB, wall time unchanged; see the PLAN entry for the benchmark. Linux is now 1.54 times the macOS size, which is the ratio to plan with.

**doze-aws with every Go service (2026-11-13, release-aws): 7,444,224 B (7.10 MiB) on darwin/arm64, 258 packages, idle 5,344 KB; 11,764,560 B on x86_64 Linux (musl), 10,561,264 B with JSONata off.** Over the "z" base (4,867,344 B / 233 on macOS, 7,481,552 B on Linux): Step Functions, API Gateway and CloudFormation together add 2.58 MB on macOS and 4.28 MB on Linux (1.66 times). The owner raised doze-aws's ceiling to 20 MB the same day; the CI line is 12,400,000 B (musl plus 5%) and 264 packages. Cross-building now needs a C compiler and an ELF archiver for the target (JSONata's `psm`): a `clang --target=x86_64-unknown-linux-musl` wrapper as `CC_x86_64_unknown_linux_musl` and `llvm-ar` as `AR_x86_64_unknown_linux_musl`.


## Limits raised to the measured values (2026-11-14, owner decision)

Main's CI had been red on the weight jobs since the React console and the doze-aws A14 to A16 merges. The owner decided on 2026-11-14 to raise
the budgets to what CI measures on the ubuntu x86_64 runners. Byte and package limits are the measurement exactly (they are the same in every
run of one commit). Idle memory is not: one sample two or three seconds after start moved by up to 870 KB between runs of the same commit
(doze-aws: 8,612 and 9,484 KB). So the method changed with this entry:

- **Idle memory is the median of three fresh starts**, each with an empty data directory, read two (`cargo xtask weight`) or three (the
  `weight-lean` and `weight-tls` jobs) seconds after the server listens. All three samples are printed.
- **An idle limit is that median plus 5%**, rounded up to the KB, for the noise that is left. Byte and package limits get no headroom.

Measured in run 43572452563 (main plus PR #7's build fixes):

| job | measured | old limit | new limit |
|---|---|---|---|
| `weight`, doze-kafka binary | 8,174,048 B | 7,800,000 B | **8,174,048 B** |
| `weight`, doze-kafka idle | 9,428 / 9,296 / 9,280 KB, median 9,296 | 8,192 KB | **9,761 KB** |
| `weight`, doze-aws idle | 8,964 / 8,952 / 9,088 KB, median 8,964 | 6,144 KB | **9,413 KB** |
| `weight-lean` binary | 5,263,296 B | 5,200,000 B | **5,263,296 B** |
| `weight-lean` idle | 6,972 / 6,884 / 6,876 KB, median 6,884 | 8,192 KB | **7,229 KB** (lowered: same rule) |
| `weight-tls` binary | 9,279,000 B | 8,750,000 B | **9,279,000 B** |
| `weight-tls` idle | 10,080 / 10,104 / 10,280 KB, median 10,104 | 8,192 KB | **10,610 KB** |

Packages did not move (doze-kafka 155 of 161, doze-aws 259 of 264, lean 127 of 130, tls 166 of 173), nor did doze-aws bytes (11,641,952 of
12,400,000). The two byte limits the weight pass of 2026-11-13 had lowered (doze-kafka 7.8 MB, tls 8.75 MB) were crossed by later merges and
raised under the same decision; both stay under the owner's hard ceilings (kafka 10 MB, doze-aws 20 MB).

**Why idle grew** (issue #36, from the `weight` job of every main push since 2026-11-12): doze-aws went from about 5.2 MB to about 9 MB in two
steps. 128eab40 (doze-aws at `opt-level = "z"`) cost about 1.4 MB: a deliberate trade for a smaller binary, accepted. The A14 to A16 merges
(`04c500b4..e1ab82d4`: Step Functions, API Gateway, CloudFormation) cost about 1.5 MB more with no request made, which points at something
built at start; it stays open in #36 as a regression to fix. doze-kafka's default and TLS builds rose about 0.3 to 0.5 MB with the React
console merge (bc4db1ac); the lean build stayed flat.

## One build: CI's measurements (2026-11-14)

Main's first CI run with the one build (TLS in the default, the registry with Avro, JSON Schema and Protobuf), run 43588988185 on PR #45,
replaces the estimates above, by the rule of "Limits raised to the measured values": bytes and packages exact, idle the median of three
plus 5%. Small, justified rises under the owner's delegation of 2026-11-14.

| job | measured | old limit | new limit |
|---|---|---|---|
| `weight`, doze-kafka binary | 10,634,592 B, 183 packages | 10,951,617 B, 186 (estimates) | **10,634,592 B, 183** |
| `weight`, doze-kafka idle | 10,488 / 10,048 / 10,576 KB, median 10,488 | 9,996 KB (estimate) | **11,013 KB** |
| `weight-lean` binary | 5,274,120 B | 5,263,296 B | **5,274,120 B** (+10,824 B: the module face's and registry's shared code reached the lean build) |
| `weight-tls-idle` | 10,932 / 10,916 / 10,936 KB, median 10,932 | 10,610 KB | **11,479 KB** |

doze-aws held (median 8,728 KB of 9,413) and the lean build's idle held (6,920 KB of 7,229). doze-kafka's idle has risen about 1.2 MB since
2026-11-12 (the console, then the registry on by default); that is in issue #36.

doze-aws, from the same PR's next run (43592223803, main with the aws-tls, aws-gaps and aws-correctness merges): 13,128,520 B and 274
packages, inside the 13,900,000 B / 280 lines its stage set; idle 9,964 / 10,036 / 10,024 KB, median 10,024 KB, so its idle line is
**10,526 KB** (was 9,413). That is +1.06 MB over the median of 8,964 KB measured before those merges; added to issue #36 beside the A14 to
A16 step. In the same run doze-kafka's idle median was 10,648 KB, inside its new 11,013 KB.


## One build: CI's measurements (2026-11-14)

Main's first CI run with the one build (TLS in the default, the registry with Avro, JSON Schema and Protobuf), run 43588988185 on PR #45,
replaces the estimates above, by the rule of "Limits raised to the measured values": bytes and packages exact, idle the median of three
plus 5%. Small, justified rises under the owner's delegation of 2026-11-14.

| job | measured | old limit | new limit |
|---|---|---|---|
| `doze`, darwin/arm64, `release` | 9 MB (ceiling 10) | about 3.8 MB | 4,592,176 B (+0.79 MB) |
| `doze`, Linux aarch64 (Lima VM), `release` | 9 MB | not measured | 4,986,168 B, 185 packages |
| `doze-app`, darwin/arm64, `release-app` | 16 MB | 15,137,792 B | 15,654,752 B (+517 KB) |
| `doze-app` packages (CI's count) | was 640, now 650 | 631 | 640 |

New packages: `doze-doctor`, `tun-rs`, `nix`, `route_manager`, `getifaddrs`, `ipnet`, `memoffset` (the network
daemon), `privesc` (UAC on Windows; on macOS and Linux the system's prompt is `doze-os`'s). The app's package line
moves to 650: the measured 640 plus the room the C1 line had. **The app's byte room is now 345 KB under 16 MB**: the
next core crates that join the CLI (the daemon, the engine, config) will not fit in the app without the lever §6.3 names
(one HTTP and TLS stack for the registry client and the front door; ureq + rustls-native-certs is the obvious
duplicate) or a size profile change; this has to be decided before D1 joins the CLI. CI now holds `doze` to 9 MB and
200 packages (the `weight` job).

**Data control (2026-11-15: the Data page, `doze-kafka data`, Empty and Erase).** Measured on darwin arm64 against main at 3636c3d2 built the same day: the
default build 8,001,424 to 8,167,424 B (+166,000 B), times 1.3747 is 11,227,858 B on ubuntu x86_64, under its 11,549,536 B line; the lean
build 4,099,056 to 4,198,448 B (+99,392 B), so its CI line rises by that times 1.3747, 5,274,120 to **5,410,754 B**, an estimate until CI
measures it. No new package in either build (143 unique names before and after in the default, 125 in the lean on Linux): the default
tree's package line goes 184 to 186 for two repeat entries (`doze-fs (*)`, `rustix (*)`), as in the registry's `kafka-registry (*)`
before. statvfs (rustix) is behind doze-fs's `space` feature, which only kafka-console turns on, so the lean build and doze-aws do not
carry it. Idle 7,952 KB on darwin (nothing new runs: the usage is walked when a page asks).

doze-aws held (median 8,728 KB of 9,413) and the lean build's idle held (6,920 KB of 7,229). doze-kafka's idle has risen about 1.2 MB since
2026-11-12 (the console, then the registry on by default); that is in issue #36.

**`weight-tls-idle` after the efficiency pass (2026-11-15).** Line not moved: main's idle with TLS rose from about 10,820 KB to about
11,300 KB at 3636c3d2, and the 11,479 KB line was measured before that. Bisected on aarch64 Linux: +268 KB, mostly 086e4b28 (`fix-correct`,
+132) and 0ee5cf74 (`fix-idle`, +68). Numbers and runs are in ci-health.md ("ci-flakes-2"); for the kafka session to explain or take back.

doze-aws, from the same PR's next run (43592223803, main with the aws-tls, aws-gaps and aws-correctness merges): 13,128,520 B and 274
packages, inside the 13,900,000 B / 280 lines its stage set; idle 9,964 / 10,036 / 10,024 KB, median 10,024 KB, so its idle line is
**10,526 KB** (was 9,413). That is +1.06 MB over the median of 8,964 KB measured before those merges; added to issue #36 beside the A14 to
A16 step. In the same run doze-kafka's idle median was 10,648 KB, inside its new 11,013 KB.

## Data control reaches main (2026-11-15)

The aws session's data-control merge (78ba6190, pushed to main) moved two lines in run 43703449990:

- **doze-aws idle: 10,548 KB** (samples 10,492, 10,692, 10,548) over the 10,526 KB line; the six runs before had medians of 9,820 to 10,140 KB.
  Bytes rose 511,112 B to 13,669,488 B (inside 13,900,000), packages 274. An A/B on aarch64 Linux (binaries cross-built on darwin with zig,
  run in the Lima VM, 7 interleaved samples each): 8,184 KB before (727d8c3f), 8,596 KB after (dae5512c), 8,384 KB after with the start-time
  size check left out. So about 210 KB is `mention_size` (run.rs, 9346ebbc), which walks the data directory on a one-shot OS thread: glibc keeps
  the thread's arena and cached stack after it ends. The other 200 KB comes with the new code (the binary is 346 KB larger on aarch64). The line
  is the median plus 5%, **11,075 KB**. The thread's share is avoidable (the walk could run before the runtime's threads start, or on a thread
  that already exists) and is listed for the aws session in ci-health.md.
- **weight-lean: 5,450,504 B** (+432 B; +368 B on the x86_64 cross-build). The only lean-tree crates the merge touched are doze-store and
  doze-runtime; `Store` now keeps its file's path (d39dd0cd), and kafka-meta opens a `Store`. Kafka never calls `Db::close`, so the closing
  compaction (58834909) does not run in the broker. The line follows: **5,450,504 B**.

## Core M3: doze-aws's module face, measured 2026-11-15, release-aws, darwin/arm64

The module face (`crates/doze-aws/src/module`, feature `module`, on by default as kafka's is) adds the module SDK to doze-aws:
`doze-module`, its derive, `doze-module-proto`, `doze-os`, `minicbor` and its derive, `hex`, `rustix`, `errno`, `bitflags` (13
`cargo tree` lines). The template, the checks and the CloudFormation calls are doze-aws's own code (its `cfn` client).

| darwin arm64, `release-aws` | `--no-default-features` | default (module) |
|---|---|---|
| doze-aws binary | 8,375,808 B | **8,592,624 B** (+216,816 B, +2.6%) |
| packages (`cargo tree`, unique lines) | 271 | **284** |
| idle | | unchanged: the module code runs only as `aws-plugin`, never in the server |

On ubuntu x86_64 (CI's measured ratio for doze-aws, 1.54) that is about +334 KB on CI's 13,128,520 B, about 13.46 MB, inside the
13,900,000 B line and the owner's 20 MB ceiling. The package line goes from 280 to **287** (CI's 274 plus the 13), a small
justified rise recorded here; CI's next run on this branch measures it exactly. doze-kafka gains only its `client` declaration
(kcat), a few strings.

### Core M3: CI's measurement (2026-11-15, PR #57, run 43641162106, ubuntu x86_64)

CI measured `doze-aws` with the module face: **13,507,440 B** (+378,920 B over main's 13,128,520 B; the estimate was about
+334 KB), **286** packages (+12), and an idle median of **10,716 KB** (samples 10,716, 10,632 and 11,016). That is over the
10,526 KB line. In the same week main measured 10,104 KB (samples 9,940, 10,176 and 10,104).

The earlier "idle unchanged" was wrong. An A/B on darwin, with five starts each and the same tree with and without the
feature, measured medians of 6,544 KB and 6,656 KB: the module face costs about **+112 KB** idle. Those are the pages of its
code, because the server never calls it. The rest of CI's +612 KB is within the run-to-run spread that issue #36 records:
several hundred KB between runs of one commit.

Those lines were for the branch as it stood on 2026-11-15. Since then main moved doze-aws's lines to the owner's ceilings
(20,000,000 B and 16,384 KB idle, 2026-11-19), so the face fits without a new byte or idle line.

### Core M3 landed on main (2026-11-21)

Re-applied on main, with the take-over of a Go module's data (`module/godata`, both modules). That adds one package to each
binary: `doze-bolt`, a read-only bbolt reader of about 300 lines with no dependencies. The package lines move to **293** for
doze-aws (280 on main, +12 for the module SDK as CI counted on 2026-11-15, +1) and **183** for doze-kafka (+1). The kafka
face's other new code (the importer, `serde` and `serde_json`, already in its tree) runs only in `kafka-plugin`'s provision.

## Workstream 2: runtime, store, timers, gateway (2026-11-27, branch `perf-runtime`), darwin/arm64

The performance review found waste at doze-aws's edges. What changed and what it measured. The machine was building other branches
throughout (load average 25 to 47), so timings are noisy; thread counts are not. Release profile unless said; loopback; 16 clients
from a bun script (`fetch`, a signature-shaped header under `--auth trust`) or 40 `curl --parallel` downloads.

**A flush on macOS is `fsync(2)`.** doze-aws never called `full_flush(false)`, so every group commit, every S3 body and every directory
flush was `F_FULLFSYNC` (3 to 12 ms, spike S6), which also empties the drive's cache for every other program. It now calls it at start,
as doze-kafka does (the reasoning is the owner's call of 2026-11-26 above: a crash of doze-aws or of macOS keeps what was flushed; only a
power cut can lose what the drive had not written; Linux is unchanged).

| 16 clients | `F_FULLFSYNC` | `fsync(2)` |
|---|---|---|
| DynamoDB PutItem (2,000) | 270 to 286 a second | 1,396 to 2,273 a second |
| S3 PutObject, 1 KiB (1,000) | 86 to 88 a second | 440 to 876 a second |

**The blocking pool is 8 threads, kept 2 s** (tokio's default: 512, kept 10 s). A burst of 40 concurrent 8 MiB GetObjects (S3 reads each
piece of a body on a blocking thread) made 34 to 45 threads, which then sat for 10 s. Peak threads by pool size, 4 bursts from bun, two
runs each; and the median of 12 bursts from curl, the sizes taking turns so the machine's load fell on each alike:

| `max_blocking_threads` | peak threads | burst time, median (min to max) |
|---|---|---|
| 512 (before) | 34, 45 | 353 ms (152 to 546) |
| 4 | 7, 7 | 323 ms (203 to 598) |
| 8 (chosen) | 11, 11 | 374 ms (235 to 826) |
| 16 | 19, 19 | 388 ms (182 to 570) |

The transfer time does not depend on the size here (the files are in the page cache; the copy is the work), so the pool is small. 8, not
4: the same pool now opens and closes the services' databases (below), and a restart resumes eight services at once. After a minute the
threads are back to 3 in every case; macOS's footprint after the burst was 6.3 to 6.6 MB in every case too (one earlier run of the old
binary held 45 MB after a burst whose 43 threads all ran; not reproduced). The saving the review counted on is Linux's: glibc keeps an
arena for each thread that ever ran at once (about 210 KB each, the 2026-11-15 measurement above), which 43 threads multiplied.

**One store writer per data directory, not per database.** Every open database had its own `doze-store-writer` thread. With S3, SQS and
DynamoDB in use, doze-aws ran 5 threads; it now runs 3 (one writer). The thread ends when the last database closes, so after the
services are reaped none is left (2 threads before, 1 after, in the after-use run below). Keyed by data directory, not by process:
`aws-cloudformation`'s and `aws-sfn`'s test binaries run dozens of servers at once, and with one thread for all of them each test's
flushes queued behind every other test's (six CloudFormation tests and one Step Functions test missed their timings, every run). DynamoDB
PutItem and S3 PutObject at once (16 clients each, three rounds) ran 1,099 to 1,413 and 379 to 830 a second with one writer against 390
to 1,413 and 216 to 795 with a writer each: within the noise.

**A service opens and closes off the serving thread.** `Service::open` (redb's open and repair, `Records::load` of every SQS message or
Step Functions execution) and `close` (the closing compaction) ran on the one thread that serves every request, at the first call and
after each idle reap. They run on the blocking pool now (`Handle::block_on`, one type-erased hand-off so the 18 services do not each
carry a copy of `block_on`); the actor's calls wait in its inbox. Measured by the test `a_slow_open_does_not_hold_up_another_service`:
another service answered after 2.0 s (the slow open) before, at once after. `Resumable::resume` runs on a task, the eight services at once,
so the ready line no longer waits for their databases. `Db::space` reads the tables' page counts in a read transaction instead of
starting a write, which waited out a commit under way.

**Timers.** `Deadlines` kept the answer of a wake-up that had awaited its save over a deadline a call armed meanwhile (lost or late); every
arm now moves a generation on and a wake-up that finds it moved keeps the earlier deadline. CloudWatch's alarm timer and Step Functions'
clock use the shared `Due` now. No nap is longer than 10 minutes (`LONGEST_NAP`; it was 24 h): the sleep is monotonic and stops while the
laptop sleeps. A task exists only while something is armed, so an idle server still has no timer.

**The gateway's accept loop** backs off 50 ms after a failed accept (out of descriptors was a busy loop and a log line per turn), caps
connections at 1024, closes a connection that sends no head for 60 s (which is also the keep-alive idle limit), and sets `TCP_NODELAY`.
The soft limit on open files is raised toward the hard one at start (macOS starts a terminal's programs at 256). **New dependency:**
`rlimit` 0.11 (doze-kafka's; it links only libc, already in the tree): +1 package (307 to 308 of the 310 line), +208 B (release profile).

**Not changed: a reused `Sleep` in `Lazy::run`.** `timeout` puts its `Sleep` inside the actor's future (no allocation); a reset one
re-registers in the timer wheel just as a new one does. Measured over a million messages through a channel on one thread: 118 to 175 ns
a message with a new timeout, 85 to 149 ns with a reset `Sleep`, 49 to 90 ns with no timer: tens of nanoseconds against a request's tens
of microseconds.

**Weight after use** (`cargo xtask weight doze-aws`, new): the server with `--idle-secs 2`, 20 PutObjects of 64 KiB, 20 SendMessages and
a ReceiveMessage, 20 PutItems, then the reap. First figures, release-aws: 8,928 and 9,136 KB resident, 1 thread. Reported, not yet a
limit.

**The whole workstream weighs** 12,305,040 B against main's 12,237,920 B (release-aws, +67,120 B: the shared timer, the writer, the
gateway's limits and timer, `rlimit`), 308 packages against 307, idle 4,912 KB (median of 4,608, 8,064 and
4,912: macOS idle readings swing that much). The blocking hand-off was first generic per service, 16,720 B more.

## Workstream 1: wakeups and polling (2026-11-27, branch `perf-wakeups`), release, darwin/arm64

What woke an idle doze-aws, and what a drained queue cost. Measured with `cargo build --release -p doze-aws`, a throwaway
server per run (`--no-console`, fresh `--data-dir`), the AWS CLI, and `top -l 2 -s 10 -pid <pid> -stats pid,cpu,idlew,csw,th`
(CPU of the second sample; context switches as the difference of the two samples, 10 s apart).

| Case | Before | After |
|---|---|---|
| No mapping, idle | 0.0% CPU | 0.0% CPU |
| One enabled SQS mapping on an empty queue | 35.6-36.3% CPU, ~250,000 switches / 10 s | 0.0% CPU, 3 switches / 10 s |
| Ten enabled SQS mappings on empty queues | 66-77% CPU, ~130,000 switches / 10 s | 0.0% CPU, 0 switches / 10 s |
| Five idle `receive-message --wait-time-seconds 20` | 0.0% CPU, 229 switches / 10 s (a re-ask every 250 ms each) | 0.0% CPU, 0 switches / 10 s |
| Fill 50,000 messages, drain with receive(10) + delete-message-batch: server CPU time | 20.9 s (5.45 s at 20,000: quadratic) | 8.0 s |

The drain's wall time (64-119 s before, 71-87 s after, same machine, runs back to back) is the disk's: every answer waits
for its commit, and the spread between runs is larger than the change. The server's own CPU time is the number that moved.

What changed:
- SQS woke every waiter of every queue on every call that was not a receive, `GetQueueAttributes` included, and the Lambda
  poller of an empty queue read that queue's attributes after each empty receive: it woke itself, forever. Wake-ups are now
  per queue (`aws-sqs/src/arrivals.rs`), fired only when the actor reports that a message was added or shows sooner (send,
  a shorter visibility, a move or redrive into the queue, a forced release, the queue's deletion), and an entry exists only
  while someone waits. The same for Kinesis (per stream, `aws-kinesis/src/signals.rs`, also `SubscribeToShard` sessions)
  and DynamoDB streams (`aws-dynamodb/src/signals.rs`).
- A receive that finds nothing is told when the queue's first hidden message shows; a long poll and the Lambda poller sleep
  until then or an arrival, not every 250 ms / every second. Only a receive copies its call.
- A queue's messages are kept by `ord` with an index of the visible ones and one of the hidden ones by when they show; a
  receipt handle carries its message's `ord`, so a delete or a change of visibility is a lookup and a receive does not go
  through the queue. A message keeps its latest 8 handles, not every one it was given.
- The Lambda pollers wait on an enabled `Notified` instead of a task spawned per loop, and parse their filters once.

Heap: a full queue costs a little more per message (two index entries); RSS after the 50,000 drain was 13.1 MB against
9.4 MB before (allocator high water while the queue was full). The idle line is unchanged: an empty SQS holds no index
and no watch.

## Workstream 3: heavy work off the event loop (2026-11-27, branch `perf-offloop`), release-aws, darwin/arm64

doze-aws answers every service on one current-thread event loop; whatever blocks it delays every other call. Measured with
`tools/loop-probe.ts` (an SQS ListQueues every 10 ms; "stall" is the probe's worst round trip while the operation runs). Before and
after ran back to back on the same machine under the same heavy load from other builds (load average 18 to 44), so wall times are
noisy; the stalls are the comparison. A quiet-machine baseline earlier the same day is in brackets.

| Operation | Stall before | Stall after |
|---|---|---|
| KMS first Sign of an RSA_4096 key (key made) | 151-951 ms [300-1030 ms] | 11-73 ms |
| KMS GenerateDataKeyPair RSA_4096 | 526-1323 ms [84-514 ms] | 5-22 ms |
| KMS GetParametersForImport RSA_4096 | 438-1563 ms [684-2032 ms] | 5-35 ms |
| Lambda UpdateFunctionCode, 30,000-file package | 5.2-6.9 s [0.94-1.13 s] | 98-246 ms |
| S3 1 GiB PUT (one request) | 64-168 ms, p50 2.6 ms | 37-60 ms, p50 0.4-0.9 ms |
| S3 1 GiB multipart upload (aws s3 cp) | 244-471 ms, p99 228 ms [138-148 ms] | 41-65 ms, p99 31-38 ms |
| S3 1 GiB CopyObject | 115-131 ms (and the region's actor held for the whole copy) | 24-30 ms, actor free |
| Logs FilterLogEvents, 100,000 events, no match | 132-155 ms [35-40 ms] | 8-15 ms |
| DynamoDB CreateBackup, 100,000 items | 230 ms [85-150 ms] | 15-30 ms |
| DynamoDB RestoreTableFromBackup, 100,000 items | 270-814 ms [185-345 ms] | 11-16 ms |

Also: ListObjects with a delimiter over 100,000 keys under one prefix read 100,005 rows in 158 ms; it now seeks past the fold (a
handful of rows, 74 us; `list_tests`). The server's resident memory after the whole run was 132 MB before (a restore held every item)
and 12 MB after.

What moved: KMS key generation, RSA decryption, every Sign and Verify and an import's unwrap run on blocking threads (`offload.rs`);
Lambda drops code trees by renaming them into `code-trash/` and empties it in one blocking job, and decodes, hashes and unpacks a
package in one; S3 sums and writes an upload in 512 KiB batches (one blocking job each, at most two batches held), flushes and names
a blob off the loop, and copies outside the actor in one blocking job, 1 MiB at a time; the CRCs take eight bytes a step; Logs reads
at most 10,000 rows a FilterLogEvents call and answers a nextToken, and parses a filter's pattern once; DynamoDB copies a backup's
and a restore's items inside the writer's transaction.

Size: 12,237,920 B before, 12,254,816 B after (+16.9 KB), with `md-5` at opt-level 3 (+48 B of that; MD5 2.2 times faster, 256 MiB
in 1.02 s then 0.45 s). `aws-s3` at opt-level 3 for the CRCs would have been +412 KB and was not taken. No new crate.

## Workstream 4: Lambda runtime, outbound calls, caps on fan-out (2026-11-27, branch `perf-lambda-outbound`), darwin/arm64

Measured with `cargo build --release -p doze-aws` (the `release` profile, not `release-aws`), a throwaway server
(`--no-console --lambda-quiet`), Python 3.9 (the system one), and bun scripts that call the API directly. Before is
origin/main db6cbc2c8.

| what | before | after |
|---|---|---|
| 1000 sequential warm no-op Python invokes, p50 / p99 / mean | 9.84 / 42.6 / 11.98 ms | 1.0–1.8 / 2.2–4.3 / 1.1–1.7 ms (six runs) |
| the same with `LogType: Tail`, p50 / p99 | 10.15 / 42.4 ms | 1.4–1.9 / 2.2–2.5 ms |
| TIME_WAIT sockets left by 1000 invokes (Python client) | 1,035 | 0 |
| 2000-message SNS fan-out to `http://localhost`: server threads at most / time until all delivered | 516 / 847 ms | 6 / 311 ms |
| idle: RSS, threads, wakeups (top, 5 s) | 7,888 KB, 4, 0 | 7,616 KB, 4, 0 |
| binary (`release`) | 22,831,312 B | 22,864,304 B (+33 KB) |

- **Where the 10 ms went:** every invocation slept at least one 2 ms step (up to ten) waiting for output to stop arriving,
  then waited for `PutLogEvents` (with the Logs durability ack) and the metrics call before answering. Now the lines are taken
  when the pipes hold nothing unread (`FIONREAD` on a second handle of each pipe, the reader let run between looks; no
  sleep; Windows keeps the old settle), the log is queued to one writer task per Lambda (started when there is something to
  write, gone when the queue is empty; one `PutLogEvents` per stream for all that is queued; at most 20,000 events wait,
  then an invocation waits for room), and the metrics are counted at once and sent by a task when an alarm watches.
  `Duration` now counts from when the process fetched the invocation (it was from when the waiter noticed).
- **Keep-alive in the Python and Ruby clients** is latency-neutral within the run-to-run spread above (the release runs
  read 0.3–0.7 ms slower at p50 than the build with only the first change, the debug runs read the same); it is kept for the
  sockets: one connection per process instead of two per invocation.
- **Fan-out:** `localhost` was resolved with `getaddrinfo` on the blocking pool for every request, and nothing capped the
  requests under way, so the pool grew to its 512 threads and they lingered. Now an IP address and `localhost` skip the
  resolver and at most 64 requests are under way in the whole process (`aws_webhook::MAX_UNDER_WAY`).
- **The pool:** at most `lambda-max-processes` (32) function processes in all; a full pool ends the one idle longest.
  **`lambda-idle-secs` default 600 → 300**: a warm process holds 6–16 MB (Python) or about 33 MB (Ruby) of RSS here, and a
  cold start costs 0.1–0.22 s (Python, Node, Ruby measured); after five quiet minutes that start is not noticed, and the
  memory is let go twice as soon after a burst.
- **Dependency:** `rustix` (features `std`, `process`) is now a direct dependency of `aws-lambda` on Unix, for
  `kill_process_group` and `ioctl_fionread`; it was already in the binary through doze-os, so it adds no package (the
  binary delta above is the whole change). `aws-sfn` now depends on `aws-webhook`, which was already linked.

## Workstream 6: the leftovers of workstreams 1-4 (2026-11-27, branch `perf-round`), release, darwin/arm64

Before is `perf-round` at 66b1d86ef (workstreams 1-4 merged), after is the branch with this workstream; both `cargo build --release -p
doze-aws`, run back to back on the same seeded data directory (100,000 S3 objects under `deep/` in a versioned bucket with a lifecycle
rule; a DynamoDB table of 100,000 small items), load average 8 to 14. "Stall" is `tools/loop-probe.ts`'s worst round trip (an SQS
ListQueues every 10 ms) while the operation runs; the idle probe's worst was 3 to 12 ms.

| Operation | Before | After |
|---|---|---|
| S3 lifecycle sweep, 100,000 keys: stall | 119, 172, 123 ms | 0.5, 2.2, 0.5 ms |
| S3 ListObjectVersions `--delimiter /`, 100,000 versions under one prefix | 10 to 17 ms (100,005 rows read) | 0.4 to 0.8 ms (a few dozen rows; `list_tests`) |
| DynamoDB DescribeTable, 100,000 items, five in a row: each / stall | 4.4 to 6.5 ms / 4.4 ms | 0.26 to 0.49 ms / 0.7 ms (counted once off the loop, kept until a write) |
| DynamoDB `doze-aws data` empty of that table (deletes and compaction): stall / total | 20.8 ms / 21 ms | 0.5 ms / 11 ms |
| Kinesis mapping, 32 shards, 2,000 PutRecords 3 ms apart (about 1,980 invocations): server CPU | 2.02, 2.08, 2.26 s | 0.88, 1.42, 0.94 s |

What changed: `doze-store` reads (`Db::read_off_loop`, `doze_store::scan`) and compacts (`Db::compact_off_loop`,
`GroupCommit::paused_off_loop`) on the blocking pool, one job each; the S3 lifecycle walk, DescribeTable's counts (and the data view's
usage counts), and DynamoDB's and Kinesis's data-view compaction use them; the S3 janitor naps at most `LONGEST_NAP`; ListObjectVersions
seeks past a folded prefix; `Lazy` numbers its answers and `Due::arm_ordered` drops an older answer's arm (CloudWatch, Step Functions,
DynamoDB); one `doze_runtime::Signals` replaces three copies and counts appends per shard, so a Kinesis mapping reads only the shards
that took records and lists them only when they changed. Not moved: the other thirteen services' data-view compaction (`Db::compact`
on the loop) and Step Functions' (its `core.rs` is workstream 5's; patch kept for the lead).

Size: `release` 23,162,720 B before, 23,311,600 B after (+148,880 B, not yet bisected: `Lazy`'s numbered answers are monomorphised per
service). `release-aws` after: 12,388,544 B, 308 packages, idle 8,000 KB (samples 8,000, 7,920, 8,032), after use 8,880 KB, 1 thread
(`cargo xtask weight doze-aws`); the `release-aws` before build was stopped when work paused. No new crate (`doze-store` turns on
tokio's `rt` feature, already linked).

## Workstream 5: the request hot path and memory (2026-11-27, branch `perf-hotpath`), release-aws, darwin/arm64

Measured on a throwaway server (`--no-console` for the loads, the console on for idle), with a bun driver that signs under
`--auth trust` (scratch `load.ts`), server CPU from `ps -o time` around the load, peak from `vmmap -summary` ("Physical
footprint (peak)"), idle heap from `heap(1)` 2.5 s after start. Base is `db6cbc2c8`; profiles were taken with `sample` on a
`release-aws` build with line tables. Every row is two or more runs; the spread is in the text.

| | base | after | what did it |
|---|---|---|---|
| idle heap | 462,640 B | **159,424 B** | one set of pattern slots a model, allocated at its first match (E) |
| idle footprint (dirty) | 3.3 MB | 2.9 MB | the same |
| binary | 12,237,920 B | 12,254,576 B | +16.7 KB |
| Lambda `Invoke`, 6 MB echo, server CPU | 520-580 ms | **44 ms** | base64 by table; payload into the tree once (D) |
| the same, peak footprint | 141-150 MB | **70-76 MB** | |
| DynamoDB `Query`, 1 MB page, server CPU | 28-31 ms | **11-14 ms** | strings copied in runs (encoder, decoder); `reply_json` without text (A3) |
| the same, one at a time, peak | 24.4 MB | 19.2 MB | |
| Kinesis `PutRecords` 500 × 10 KB, server CPU | 200-214 ms | 131 ms | base64 by table (the rest is Kinesis' own work) |
| SQS `SendMessage` × 10,000, `--iam off` / `soft`, server CPU | 2.1-2.8 s / 2.3-2.7 s | 2.2-2.3 s / 2.1 s | soft costs no more than off within noise (B, C, A2) |
| Step Functions, 5,000 executions with 10 KB input, peak | 86-88 MB | **67-69 MB** | a succeeded execution drops the interpreter's input copy (F) |
| access log, 50,000 new rows into a full log | 113 ms | 14 ms | a recency list instead of a scan of 2,000 rows a row (B; `cargo test -p aws-iam --release accesslog_bench -- --ignored`) |

What the profiles showed and what changed:

- **base64** (`aws-core`) searched the 64-character alphabet for every character: 1,850 of 2,679 samples of a 6 MB `Invoke`, most
  of a 5 MB `PutRecords`. A 256-entry table.
- **JSON strings**: the encoder pushed a string a character at a time (half of a 1 MB `Query` page's encode); it now copies the runs
  that need no escape. The decoder finds a string's end with one slice scan.
- **`reply_json`** wrote the handler's `Value` to text and decoded it back leniently, then copied every string again (`detach`):
  1,530 of 3,542 actor samples of a `Query`. `handler::tree` reads the value into the arena by the shape, with the same checks; a
  test holds it to the text path byte for byte.
- **Lambda `Invoke`**: the payload went to base64 in a `Value`, to text, through the decoder, then Lambda parsed the 8 MB body
  again, decoded the base64 again and built a `Value` of the payload to validate it. Now the body is added to the decoded tree as
  the blob (`Service::payload_aside`, Lambda's two invoke operations), read from there, and checked without building a value.
- **Patterns** were built three times a model (gateway, bus, service), 80 B a slot, 1,476 slots over the 18 models, at start.
- **authz**: every service but SQS and Kinesis reads its needs from the decoded tree (`aws_peers::input::In`) instead of parsing the
  body again; SQS and Kinesis are workstream 1's to switch.

Found and left to their owners: `doze_store::Records` keeps each record's encoded bytes beside the record (`Row::written`) to
tell a change, which doubles every table's memory (a finished Step Functions execution is held twice); an SNS `Publish` to ten SQS
subscriptions takes about 70 ms, nearly all of it ten durable SQS commits one after another (the bus's serialization is about 1%
of it, so no typed fast path was added for it); idle RSS moves between 4.5 and 7.9 MB from start to start with the same 2.9 MB
footprint, which is file-backed text paged in or not (the noise #36 records), not heap.

## Workstream 7a: the store, read-your-writes, compaction everywhere, and the size of the round (2026-11-28, branch `perf-w7a`), release-aws, darwin/arm64

Measured on throwaway servers (`--no-console`, fresh `--data-dir`) of `release-aws` builds, with bun drivers that sign under
`--auth trust` and `tools/loop-probe.ts` (an SQS ListQueues every 10 ms; "stall" is its worst round trip). Base is `perf-round` at
0a57d5545 (workstreams 1-6). The machine was building other branches throughout (load average 23 to 38): rates are noisy, memory
and stalls much less so. Every row is two or more runs.

| | base | after |
|---|---|---|
| Step Functions, 5,000 executions with 10 KB input, footprint after | 67.6 MB (RSS 47.3 MB) | **16.2 MB** (RSS 19.7 MB); 43.0 MB with the hash alone |
| SQS, 100,000 messages sent, footprint after | 84.6 MB (RSS 21.8 MB) | 84.3 MB (RSS 20.8 MB): unchanged, see below |
| DynamoDB PutItem, 16 clients, 2,000 items | 730 to 2,428 a second, server CPU 0.79 to 1.15 s | **5,457 to 15,901 a second**, CPU 0.21 to 0.34 s |
| `doze-aws data compact` after deleting one of two 100,000-event log groups (53 MB back): stall | 568, 1,100, 1,287 ms | 3.8, 151, 196 ms |
| idle (`cargo xtask weight doze-aws`) | | 5,184 KB (samples 7,744, 5,184, 4,800), after use 6,784 KB, 1 thread, 308 packages |

**`Records` keeps a length and a hash of what it wrote, not the bytes.** `Row::written` held each record's encoding to tell a change,
so every table was in memory twice. It is a 16-byte `Seen` now: the length and std's SipHash-1-3 (`DefaultHasher`, fixed keys,
never stored) of the encoding. Two different encodings of one length that hash alike would skip one write: one in 2^64 a change, and
no record can be made to collide on purpose without the keys. No new crate. SQS is unchanged by it: its messages were never
`Records` (they say what changed themselves); what an SQS queue of 100,000 messages holds is the messages and their two indexes.

**Read-your-writes (`doze_store::pending`).** A database's queued, not yet committed writes are kept by the store (an `Arc` of the
batch the writer applies, so no copy) and laid over the file by `Db::get`, `Db::scan`, the row tables' reads and DynamoDB's
`Disk::get`/`Disk::scan`, in the order the writer applies them. An entry leaves after its commit returned. A failed commit, or a
queued write that fails on the writer (review fix B: before, it was dropped alone, and the later writes judged against it still
committed), fails the database: its batch's transaction is aborted, the overlay is dropped before any caller hears, every write not
yet committed answers an error, and the writer refuses the database's writes until it is opened again (a compaction no longer clears
that). A read that cannot see the overlay (`read_off_loop`, DynamoDB's counts) waits for the queued writes first.

*The read-uncommitted window.* AWS's reference: a strongly consistent DynamoDB read reflects every write that received a successful
response before it. doze-aws gives that (a write's caller hears only after its flush, and every read sees the file and the overlay),
and one thing more: a read can also see a write that is queued and not yet acknowledged. If that write's commit then fails, the read
saw a write the file never had, and the write's caller (and every caller after it) gets an error. The window is from the write's
queueing to its commit (the flush under way and the next, milliseconds), and it closes for good with the failure: from then on no
read sees anything the file lacks, and no write is acknowledged until the region is opened again. A commit or a queued write fails
only when the disk does (a full or failing disk) or a stored record cannot be read (a DynamoDB restore's), so a failure is rare and
ends the region's writes until it is reaped or restarted. What each answer waits
for:

| service | before | after |
|---|---|---|
| DynamoDB | a write's answer waited for its commit, inside the actor, so the next call waited too | the answer still waits for its commit (outside the actor: `Answer::durable`); the next call runs at once and reads the queued write; stream consumers are woken after the commit; a backup's or restore's copy (work inside the transaction, which the overlay cannot show) still waits inside the actor; a time-to-live tick's commit is waited for by its timer task |
| Step Functions | the answer waited for its commit outside the actor (`Answer::durable`) | the same; a finished execution stays in memory until its record is committed (review fix B: it left at staging, so a failed commit lost it while ListExecutions listed it), then is read back from disk |
| the others | the answer waits for its commit | unchanged (their writes are laid over too, which only matters to a read before the ack) |

**Step Functions keeps finished executions on disk.** Once a finished execution's record is committed it leaves memory, at the next
call (`Records::evict`, `Core::flush`; a commit that fails keeps it) and a `Summary` stays in the index (what ListExecutions shows and filters on, what `trim` and the data view
count); describe, stop, redrive and DescribeStateMachineForExecution read the record back; a restart reads only the running ones
(`Records::load_where`). The definition each execution carried as its own `String` is a shared `Arc<str>` (`finished::Def`), written
as the same text: the record format and its version are unchanged, so old files read as before.

**The data view's compaction is off the loop in thirteen more services** (apigateway, cloudformation, cloudwatch, eventbridge, iam,
kms, logs, s3, scheduler, secrets, sns, sqs, ssm: `Db::compact_off_loop`; SQS's `Persist` as DynamoDB's `Disk`). Lambda's is the
lambda workstream's. The residual 150 to 200 ms in the table is SQS's own compaction, which the probe (an SQS call) waits for.

**The size of the round.** On darwin/arm64 a Mach-O segment is a whole number of 16 KiB pages, so the file grows in 16 KiB steps
and hides or exaggerates a change; the sum of the sections (`size -m`) is the honest number. `release-aws`, each workstream's merge on
`perf-round` (`cargo build --profile release-aws -p doze-aws`):

| commit | file | sections | sections, change |
|---|---|---|---|
| main db6cbc2c8 | 12,237,920 | 11,987,667 | |
| workstream 2 (a0219644c) | 12,305,040 | 12,059,227 | +71,560 |
| workstream 1 (420201da9) | 12,321,696 | 12,073,499 | +14,272 |
| workstream 3 (a2301ff44) | 12,338,576 | 12,094,223 | +20,724 |
| workstream 4 (66b1d86ef) | 12,355,216 | 12,116,297 | +22,074 |
| workstream 6, reads and compaction off the loop (290d7ef62) | 12,371,808 | 12,119,189 | +2,892 |
| workstream 6, DescribeTable counts (222ca254d) | 12,371,968 | 12,134,117 | +14,928 |
| workstream 6, numbered answers (77240eddb) | 12,388,512 | 12,141,513 | +7,396 |
| workstream 6, the rest (to fc47014d5) | 12,388,544 | 12,148,185 | +6,672 |
| workstream 5 and Step Functions' compaction (0a57d5545) | 12,405,264 | 12,169,021 | +20,836 |
| this workstream, the hash (1f1379235) | 12,421,760 | 12,185,393 | +16,372 |
| this workstream, all of it (4a9db5fb5) | 12,471,808 | 12,231,473 | +46,080 |

The round is +233,888 B of file and +243,806 B of sections over main; the target was +100 KB and it is not met. What `cargo bloat`
(the same profile with symbols) shows: no one generic is to blame. Workstream 6's guess, `Lazy::call_numbered` per service, is the
7.4 KB of 77240eddb. Workstream 2's +71.6 KB is mostly the services' `open` and `close` moved out of their actors into
`off_the_loop::blocking::<S>` (34 instances, 62 KB, with the actors' polls 66 KB smaller: a move plus the new timer, writer and
gateway code). Under fat LTO a small change moves whole functions in or out of their callers (Step Functions', DynamoDB's and
CloudWatch's `handle` came out of `serve` here: 68 KB out, 66 KB in), so a per-commit attribution finer than the table is noise of
some KB. Two tries to shrink this workstream's part (the hash out of line, one compaction future for every service) measured
+1,408 B and were dropped. The one large structural waste found is old: the same generic instantiated in several crates (release
builds do not share generics), 234,804 B of copies over 1,135 names on main and 246,552 B now; the largest are std's sorts of
`String` (16 copies each) and hashbrown's rehash (25). Collapsing those (sorting through one non-generic helper, fewer distinct
map types) is the trim pass's, not this workstream's.

## Workstream 7b: the last hot-path and Lambda items (2026-11-28, branch `perf-w7b`), release-aws, darwin/arm64

Base is `perf-round` at 0a57d5545, after is the branch with items 1-4 (`cargo build --profile release-aws -p doze-aws`, both); run
back to back, alternating, on fresh data directories, with workstream 5's bun driver (`load.ts`: a fake SigV4 header under `--auth
trust`), server CPU from `ps -o time` around the load, peak from `vmmap -summary`. The machine was loaded (load average 27 to 65): the
spread is wide, and every row is two or more runs of each.

| | base | after | what did it |
|---|---|---|---|
| SQS `SendMessage` × 10,000, `--iam soft`, server CPU | 2.25-2.46 s | 2.25-2.39 s | authz reads the decoded input (item 1); inside the noise, as workstream 5 found elsewhere: an SQS body is small |
| the same, `--iam off` | 1.96-2.42 s | 1.91-1.96 s | (no authz: the noise) |
| Lambda `Invoke`, 6 MB echo, server CPU (6 invokes) | 0.32-0.33 s (about 54 ms each) | **0.08 s (about 13 ms each)** | the answer carried whole beside the JSON, not base64 and back (item 2) |
| the same, peak footprint | 62.8-66.4 MB | **47.8-53.7 MB** | |
| SNS `Publish` to 10 SQS subscriptions, one at a time, each | 7.8-13.5 ms | **3.2-3.8 ms** | the deliveries side by side, their commits grouped (item 3) |
| the same, server CPU for 101 publishes | 0.53-0.58 s | 0.19-0.22 s | fewer commits |
| `Claim::parse` saved a verified request (`--auth verify`) | | 0.65-0.74 µs | `aws_auth::begin_claimed` (item 4; `cargo test -p aws-auth --release claim_read_bench -- --ignored --nocapture`) |
| binary | 12,405,264 B | 12,405,296 B | +32 B |

Every queue got every message after the change (21 of 21 in each of 10 queues for 20 publishes and the warm one). The
6 MB invoke was measured before workstream 5's own number (44 ms) because the machine was busier; the ratio is what to read.

What changed: SQS and Kinesis authz use `aws_peers::input::In` (the last two services); Lambda's synchronous `Invoke` answers with
`RestReply::body` = `aws_wire::rest::whole(payload)` and the gateway writes it through `jsonout::render_with`, while a caller on the bus
gets `Payload` back in the JSON (`RestReply::payload_in_json`, in `Peers::call_rest*` and Lambda's `Service::call`); SNS's `fan_out`
runs its deliveries through `together::all` (no task spawned, at most 16 in flight, polled in the actor's task); the gateway's
`head::authenticate` and the web signature check call `begin_claimed` with the claim the pipeline already read. No new crate.

Also in this workstream, not measured for speed: an asynchronous `Invoke` dropped by a full queue is marked in the console's Live
(DROPPED beside its 202, and a Needs a look chip; nothing more is kept: the record reads it from the call's 8-byte summary), seen
on a server after 10,030 async invokes to a sleeping function (22 dropped); and two Lambda tests that failed under load were two real
faults (the pool's idle-longest tie within a millisecond; the Python shim flushing after its answer) and one test reading order
from the log: before 26 and 27 of 30 runs of the crate passed them, after 30 of 30, and 30 of 30 with 18 more CPU burners.

## Review fixes B: the overlay's failure path, heavy turns on the blocking pool, one KMS key made once (2026-11-28, branch `review-b`), release-aws, darwin/arm64

Base is the PR's tip 126b051f3; after is this branch (`cargo build --profile release-aws -p doze-aws`, both). The read-your-writes
fixes (a queued write that fails fails its database, Step Functions keeps a finished execution until its commit) are described in
"Workstream 7a" above.

**Heavy jobs take turns (`doze_runtime::heavy`).** The blocking pool is eight threads (workstream 2). Every service opens and closes
there, and so did the bulk and CPU jobs, unbounded: eight RSA_4096 keys being made at once held every thread, and a service reaped
while idle waited for one of them to finish before it could open. The heavy jobs now take one of four turns first (a process-wide
`tokio::sync::Semaphore`, waited on the event loop, so a waiting job holds no thread): KMS key generation and RSA, elliptic-curve and
import work (`offload.rs`), Lambda's package unpack, code removal, trash emptying and runtime check, S3 copies and upload batches,
API Gateway's client certificates, Logs Insights runs, and every `paused_off_loop` compaction. Open, close, downloads' reads and
short jobs always have the other four threads. Measured with a bun driver (`reopen-probe.ts` in the round's scratch directory):
eight fresh RSA_4096 keys, `--idle-secs 2`, wait until SQS and KMS are reaped, start the eight first Signs, and 100 ms later time an
SQS ListQueues (SQS's reopen). Two runs of five rounds each, load average 6 to 21:

| | before | after |
|---|---|---|
| SQS reopen during eight RSA_4096 first Signs | min 4.6 / 8.6 ms, median 134.5 / 112.3 ms, max 338.0 / 291.5 ms | min 0.7 / 0.9 ms, median 0.8 / 0.9 ms, max 0.9 / 1.8 ms |
| the eight Signs, all done | 730 to 1,328 ms | 1,012 to 1,865 ms (four keys made at a time) |

An open or close that awaited a heavy job could still wait on it (none does: Lambda's open hands its trash to a task and goes on);
`Store::read_off_loop` (a long read) is not a heavy job and still runs beside open and close.

**A key's first RSA material is made once (`aws-kms/src/making.rs`).** Concurrent first uses of one RSA key each made its
material off the actor, and all but the first were thrown away. Now the first call to ask makes it; the others wait (on the event
loop, holding no thread or turn) until the actor has it, and are asked again. Eight concurrent first Signs of one fresh RSA_4096
key, the same driver with one key (`--same`), four rounds:

| | before | after |
|---|---|---|
| keys made for eight first Signs (`concurrent_first_uses_of_a_key_make_its_material_once`, four Signs) | eight (four) | one (one) |
| the eight Signs, all done | 699 to 1,209 ms | 124 to 931 ms (one prime search, whose length varies) |
| server CPU for the four rounds | 15.2 s | 2.1 s |
| SQS reopen meanwhile | median 37.1 ms, max 146.3 ms | median 0.8 ms, max 0.8 ms |

Size: 12,488,416 B before, 12,505,120 B after (file; sections 12,263,565 then 12,279,417 B, +15,852 B: +13,552 for the failure
path and the heavy turns, +2,300 for the KMS dedupe). No new crate; `doze-store` now depends on `doze-runtime` (a workspace crate
every service already links).

## Trim pass: duplicate generics, measured and left (2026-11-30, PR #212, closed), release-aws

Release builds emit a generic once per crate that instantiates it. On main 198d2d4d9, `cargo bloat` on darwin release-aws (symbols
kept) finds 1,178 names emitted more than once, 248,452 B beyond the first copy of each. It is a long tail: drop glue is 29.7 KB
over 323 names; the largest single names are std's stable sort of `String` (16 copies, about 17.4 KB with its driver), of
`(String, String)` pairs (10 copies, about 10.5 KB), and hashbrown's `rehash_in_place` (24 copies, 4.4 KB). One non-generic
helper per sort would recover about 30 KB (0.2%) through 109 call sites.

lld's identical code folding, on release-aws doze-aws on Linux (Lima `doze-ubuntu`, aarch64, Rust 1.99.1):

| linker | file | .text |
|---|---|---|
| GNU ld | 15,475,704 B | 8,444,020 B |
| rust-lld (x86_64 Linux's default, what CI's weight job measures) | 15,410,936 B | 8,443,968 B |
| rust-lld `--icf=safe` | 15,410,936 B | 8,443,968 B: rustc emits no address-significance table, so nothing folds |
| rust-lld `--icf=all` | 15,107,000 B (-303,936 B, -2.0%) | 8,250,752 B |

`--icf=all` passed a differential smoke and doze-aws's 85 integration tests, but it can fold identical read-only data, so two
distinct immutable statics may share an address, against Rust's guarantee; tests cannot show that nothing relies on it. Decision
(review of #212): not `--icf=all`; `--icf=safe` gains nothing; the hand-written helpers are not worth the churn while doze-aws sits
about 5 MB under its 20 MB line. Re-measure `--icf=safe` if rustc starts emitting address-significance tables.


## DynamoDB imports read zstd (2026-12-09), release-aws

`ImportTable` with `InputCompressionType` `ZSTD` decodes with `ruzstd` 0.9 (pure Rust, MIT), `default-features = false,
features = ["std"]`: no checksum hashing, so no `twox-hash`. Its encoder is used only by a test. darwin release-aws doze-aws, the
same tree with and without the decoder:

| | before | after |
|---|---|---|
| file | 12,521,824 B | 12,588,464 B (+66,640 B, 0.5%) |
| packages | 228 | 229 (`ruzstd`) |
| idle | 7,824 KB | 7,760 KB (noise) |

The line (20 MB, 310 packages, 16 MB idle) is unchanged. `cargo deny check` passes.

## DynamoDB multi-attribute index keys and vector search (2026-12-10), release-aws

Global secondary indexes with up to four partition and four sort key attributes, a version-2 table record with the migration
that rewrites version-1 rows at open, and `SearchVectors` as an exact search over the table's items with a top-K heap. No crate
was added. Nothing is held in memory for a vector index: a search streams the items and keeps at most `TopK` keys, then drops
them. darwin release-aws doze-aws, `cargo xtask weight doze-aws` on the base (97103710) and on the branch:

| | before | after |
|---|---|---|
| file | 12,588,464 B | 12,638,320 B (+49,856 B, 0.4%) |
| packages | 229 | 229 |
| idle | 7,808 KB | 7,584 KB (noise) |
| after use, once idle | 11,456 KB | 11,200 KB (noise) |

The line (20 MB, 310 packages, 16 MB idle) is unchanged.

## Held operations: accept and store instead of 501 (2026-12-09, branch `held-ops`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, origin/main edf98899 and this branch measured the same afternoon, each run twice (idle is the
median of three fresh starts):

| | main | held-ops |
|---|---|---|
| Binary | 12,505,024 B | 12,554,928 B (+49,904 B) |
| Packages | 228 | 228 (`doze-store` and `serde` were already linked; the gateway now names them) |
| Idle RSS | 7,552 / 7,664 KB | 7,744 / 7,824 / 7,840 KB (about +200 KB) |
| After use, once idle | 10,880 KB, 1 thread | 10,896-11,200 KB, 1 thread |

Where the idle rise is (`vmmap --summary` of each binary idle, empty data directory, twice each): `__TEXT` resident 9,628 KB to
9,788 KB and `__DATA_CONST` 813 KB to 829 KB; every other region, the heap included, is the same. It is clean code pages of the
larger binary that startup touches and 16 KB of relocated constants (the embedded `refuse` table), not memory anything holds:
nothing of the held layer is made at start. The held book (`<data-dir>/held/held.redb`) is opened by the first held call, and a
tag call opens it only when the file exists.

## Trim pass 2: room for SES under the line (2026-12-10, branch `trim-aws`), release-aws

SES (PR #20) measured 20,378,672 B on CI's Linux x86_64 weight job (run 48405549138), over the 20,000,000 B line; main was
19,484,200 B (run 48394805374). This pass wins the room back without dropping a feature, a service, a console page or a font. The
line is unchanged.

Linux x86_64 here is a cross-build (zig 0.15.2 as the linker, glibc 2.35 target), which links libunwind statically and so reads
about 33 KB more than CI (main: 19,517,440 B here, 19,484,200 B on CI). Each step against the one before:

| step | Linux x86_64 file | change |
|---|---|---|
| main (ebba6037) | 19,517,440 B | |
| 1. `RUST_LOG` filtered by `Targets`, not `EnvFilter` | 19,214,336 B | -303,104 B |
| 2. the console's text files as zstd against a trained dictionary | 19,010,656 B | -203,680 B |
| 3. the model tables as zstd, unpacked on first read | 18,431,264 B | -579,392 B |
| 4. CloudWatch series built from a `Vec` | 18,397,344 B | -33,920 B |
| total | | -1,120,096 B (-5.7%) |

Rebased on main fbac433e (DynamoDB multi-attribute keys and vector search, +69,728 B): main 19,587,168 B, this branch
18,473,136 B (-1,114,032 B).

darwin/arm64, `cargo xtask weight doze-aws`:

| | file | packages | idle | after use, once idle |
|---|---|---|---|---|
| main | 12,588,464 B | 229 | 7,904 KB | 11,696 KB |
| this branch | 11,595,952 B (-992,512 B) | 226 | 7,824 KB | 11,792 KB |

SES on this branch (origin/ses merged, its two models regenerated, the console rebuilt), Linux x86_64 cross-build: 19,307,160 B
on main fbac433e (19,231,352 B on ebba6037), against 20,412,856 B for SES alone, so about 19.27 MB on CI: about 0.7 MB under
the line.

Where the bytes were (Linux, main): `.text` 12.4 MB, `.rodata` 3.3 MB (1.25 MB of it the console), `.eh_frame` and its header
2.3 MB, `.rela.dyn` 0.8 MB (33,923 relative relocations, 27,194 of them pointers from `.data.rel.ro` into `.rodata`: panic
locations and `&str`s), `.data.rel.ro` 0.7 MB. By crate (`cargo bloat`): std 1.0 MiB, CloudFormation 940 KiB, DynamoDB 640 KiB,
Lambda 633 KiB; `regex-automata` and `regex-syntax` 171 KiB, there only for `EnvFilter`.

1. **Logging.** `EnvFilter` brings a regex engine for span and field filters nobody passes to doze-aws. `Targets` (the same filter
   doze-broker uses since 2026-11-15) reads `info`, `aws_sqs=debug` and `warn,aws_s3=trace`; a filter it cannot read (a span or
   field filter) prints one line to stderr and logs at `info`, as `EnvFilter` did with a bad filter. `regex-automata` and
   `regex-syntax` leave the tree.
2. **Console.** The embedded files were gzip (1,250,830 B). They are now zstd level 22 against a 64 KiB dictionary trained on the
   bundle (`console/apps/aws/scripts/train-dict.ts`, run by hand; the dictionary is `web-dist/zstd.dict`, outside `console/` so
   Tailwind does not scan it): 1,026,355 B with the dictionary. The server unpacks a file with `ruzstd` (already linked for DynamoDB
   imports) and serves it plain, with its `ETag` and a 304 when it matches; no `Content-Encoding`, so every browser gets the same
   bytes (the e2e suite runs in Firefox, WebKit and Chromium). The console is local: the unpacking costs well under a millisecond
   a file and only when a page is opened. Measured and not taken: zstd per file without a dictionary (-45 KB), brotli (better
   ratio, but a decoder of about 100 KB plus its 120 KB dictionary), solid chunks of several files (about the same size, but a
   request unpacks a whole chunk).
3. **Model tables.** The 21 models' words and string pools were 757,982 B of read-only data. The generator now writes each as one
   zstd frame (level 19, the `zstd` crate, build time only; same bytes on every machine), 191,712 B in all, and
   `aws_schema::tables::Tables` unpacks a model the first time it is read and keeps it. A service that is never called never
   unpacks its model. The largest (SSM, 110,075 B) unpacks in 0.6-0.9 ms, once; a lookup after that costs 10 ns (one `OnceLock`
   load more than before). Idle is unchanged (the tables were pages only mapped when read; now they are heap only allocated when
   read). A test unpacks every model and checks the sizes the generator wrote (`aws-modelcheck`, `walk.rs`). With the `ruzstd`
   encoder instead (Fastest is the only level it implements) the frames would be 310,150 B.
4. **CloudWatch.** `BTreeMap`'s `FromIterator` makes a sort and a builder per iterator type: metric math had 14 of them, 43 KB.
   `Ts::new` takes a `Vec`, and a series made from a map keeps the map.

Hot path: SQS SendMessage, ReceiveMessage, DeleteMessage and DynamoDB PutItem, GetItem, 4 loops of 1,500 rounds (30,000
requests), main and this branch alternating, three runs each, on a busy machine (load 13-17, so wall time is noise). Server CPU:
main 5.17 s, 5.01 s, 4.70 s (mean 4.96 s); this branch 4.80 s, 4.91 s, 5.23 s (mean 4.98 s): +0.4%, within noise.

Tried and not taken:

- `-Cforce-unwind-tables=no`: no change under fat LTO (std's unwind-table attribute survives inlining; the FDE count drops only
  without LTO). `.eh_frame` stays.
- Packed relative relocations (`-z pack-relative-relocs`, RELR): about -0.8 MB, but the loader must be glibc 2.36 or newer and
  release builds target Ubuntu 22.04 (glibc 2.35). A choice for the owner when the glibc floor moves.
- A non-PIE binary: would drop the relocations too, and ASLR with them. Not taken.
- `--icf=all`: refused in #212's review (it can merge distinct statics); unchanged.
- Duplicate crates: only `getrandom` (two versions) and build-time `syn`; nothing to win.
- `rt-multi-thread` in tokio: only dev builds have it.
- Still on the table, not needed now: one non-generic `spawn` for the services' tracked futures (about 120 KB, 45 call sites),
  shared helpers for `BTreeMap<String, String>` collection and string sorts (150-200 KB over many crates), and the SDK's own
  generics (`doze_runtime`'s task harness, `doze_store`'s rows), which belong to doze-dev/doze.

The line (20,000,000 B, 310 packages, 16,384 KB idle) is unchanged.

## SES, both APIs, in doze-aws (2026-12-10, branch `ses`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, before (main 2fac5198, after trim pass 2) and after (the same tree with SES v1 and v2, `aws-ses`,
`mail-parser` without `full_encoding`, the two models generated as zstd frames like the rest):

| | before | after |
|---|---|---|
| file | 11,595,952 B | 12,244,032 B (+648,080 B, +5.6%) |
| packages | 226 | 233 (+7) |
| idle resident, median of 3 | 7,824 KB | 7,968 KB (+144 KB) |
| after use, once idle | 11,792 KB | 11,552 KB (noise) |

The two generated model crates are most of the file's growth (SES v2 has 117 operations); their tables are zstd frames, unpacked
the first time SES is called. `mail-parser` (without `full_encoding`: no `encoding_rs` tables) reads raw messages. SES makes
nothing at start (one lazy actor, opened by the first SES call or `/_doze/ses/` request). Before trim pass 2, SES measured
20,378,672 B on CI's Linux job, over the line; trim pass 2 measured SES on its branch at about 19.3 MB on Linux. Every line stays
under `xtask/weight-limits.txt` (20 MB, 310 packages, 16 MB idle); no limit moved.

## SES mail reader and relay under doze (2026-12-11, branch `ses-reader`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, before (main ebf8c601) and after (the same tree with the search and recipients endpoints, links
opening in a new tab, the relay's last outcome in the settings, SES naming members for Recent calls, and the `ses` block of the
module's schema):

| | before | after |
|---|---|---|
| file | 12,460,304 B | 12,477,008 B (+16,704 B, +0.13%) |
| packages | 233 | 233 |
| idle resident, median of 3 | 8,048 KB | 8,000 KB (noise) |
| after use, once idle | 11,760 KB | 11,904 KB (noise) |

No new dependency; the reader is the console's (in the embedded bundle). Nothing is built at start. No limit moved.

## Container-image Lambda functions (2026-12-12, branch `aws-containers`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, before (main 884c9716) and after (the `aws-containers` crate: the Docker Engine API over a Unix
socket, image functions run in containers, the module's `containers` block, the Code tab's engine line):

| | before | after |
|---|---|---|
| file | 12,510,528 B | 12,610,768 B (+100,240 B, +0.80%) |
| packages | 232 | 235 (+3: `aws-containers`, and `want` and `try-lock`, which hyper's `client` feature brings) |
| idle resident, median of 3 | 8,160 KB | 8,112 KB (noise) |
| after use, once idle | 11,952 KB | 11,920 KB (noise) |

The engine client is hyper's own HTTP/1 client on a `UnixStream`, driven inside each call: no new HTTP stack, no task or
thread at start. Nothing about containers is touched until an image function is invoked (the engine is looked for then, and
kept); a start reads one marker file only if an earlier run used containers. No limit moved.

## The engine doze hands, adopted (2026-12-12, branch `aws-adopt-containers`), release-aws, darwin/arm64

`cargo xtask weight doze-aws` after the change (SDK `sdk-v0.13.0`, the `CONTAINERS` capability, the handed engine, owner and
gateway address). Before is main 066de42d as the `aws-containers` entry above measured it (same tree), not measured again:

| | before | after |
|---|---|---|
| file | 12,610,768 B | 12,610,880 B (+112 B) |
| packages | 235 | 235 |
| idle resident, median of 3 | 8,112 KB | 8,064 KB (noise) |
| after use, once idle | 11,920 KB | 11,696 KB (noise) |

No new dependency (the name lookup is tokio's `lookup_host`, already linked). Nothing is contacted or resolved at start: the
gateway's name is looked up once, at the first image invocation on the engine doze handed. No limit moved.

## ECR and its registry in doze-aws (2026-12-12, branch `aws-ecr`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (main 0e08dce4 merged into `aws-ecr`: `aws-ecr`, `aws-model-ecr`, the SDK's `doze-oci` and
`doze-oci-registry` at `sdk-v0.13.0`, streamed web requests in the gateway, and the ECR console page in the bundle). Before is main
0e08dce4 as the adopted-engine entry above measured it. On main 066de42d the same change measured +300,032 B, and on 884c9716 +300,080 B.

| | before | after |
|---|---|---|
| file | 12,610,880 B | 12,910,864 B (+299,984 B, +2.4%) |
| packages | 235 | 241 (+6: `aws-ecr`, `aws-model-ecr`, `doze-oci`, `doze-oci-registry` and what they bring) |
| idle resident, median of 3 | 8,064 KB | 8,288 KB (+224 KB) |
| after use, once idle | 11,696 KB | 11,888 KB (+192 KB) |

The ECR model (62 operations, zstd frames like the rest) and the registry crate are most of the file. Nothing is built at start:
ECR's actors, its content stores and its token key are made by the first ECR call or `/v2/` request.

### The byte line moves to 30 MB (2026-12-12)

CI's x86_64 Linux weight job on the branch (run 48915060118, job 150440003456, before main 0e08dce4 was merged in) measured
20,430,192 B, 245 packages, idle 14,836 KB (samples 14,836, 14,872, 14,588) and 17,388 KB after use, against 19,891,504 B on main:
430,192 B over the 20,000,000 B line, while idle stayed under its 16,384 KB line. The bytes are ECR's API and control plane and the
registry behind its login; nothing of it runs at start. The owner, the same day: "doze-aws lets up the limit to 30 mb. 30 mb wont
hurt us." The byte line in `xtask/weight-limits.txt` is now 30,000,000 B; the package line (310) and the idle line (16,384 KB) are
unchanged.

## ECS clusters and task definitions (2026-12-12, branch `aws-ecs`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (main c215c3cd with `aws-ecs` and `aws-model-ecs`: ECS's model, clusters and task
definitions). Before is the ECR entry above (main has not changed the binary since).

| | before | after |
|---|---|---|
| file | 12,910,864 B | 13,010,544 B (+99,680 B, +0.8%) |
| packages | 241 | 243 (+2: `aws-ecs`, `aws-model-ecs`) |
| idle resident, median of 3 | 8,288 KB | 8,256 KB (samples 8,304, 8,256, 8,224) |
| after use, once idle | 11,888 KB | 11,840 KB |

Most of the bytes are ECS's model (88 operations, zstd frames like the rest). Nothing is built at start: ECS's actor and its
database are made by the first ECS call.

## ECS tasks on the container engine (2026-12-12, branch `aws-ecs-run`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (on `aws-ecs`: tasks run by a supervisor each, the engine's network, port, health and load
calls in `aws-containers`, and ECR's image archive). Before is the `aws-ecs` entry above.

| | before | after |
|---|---|---|
| file | 13,010,544 B | 13,160,544 B (+150,000 B, +1.2%) |
| packages | 243 | 243 |
| idle resident, median of 3 | 8,256 KB | 8,512 KB (samples 8,560, 8,512, 8,512; +256 KB) |
| after use, once idle | 11,840 KB | 12,352 KB |

No package is added (`tokio-util` and `aws-seal` were in the binary already). Nothing is started: no engine is looked for until a
task runs, and a start reads ECS's database only when a marker says a task once ran. The idle rise is within what a larger text
section touched at start gives; nothing new is built at start.

## ECS services (2026-12-12, branch `aws-ecs-svc`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (on `aws-ecs-run`: services, their rolling deployments and the reconciling that keeps their
desired count). Before is the `aws-ecs-run` entry above.

| | before | after |
|---|---|---|
| file | 13,160,544 B | 13,193,888 B (+33,344 B, +0.3%) |
| packages | 243 | 243 |
| idle resident, median of 3 | 8,512 KB | 8,608 KB (samples 8,608, 8,624, 8,608; +96 KB) |
| after use, once idle | 12,352 KB | 12,160 KB |

Nothing runs at start: services are reconciled after a start only when a marker says a task once ran here.

## ECS console pages (2026-12-12, branch `aws-ecs-ui`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (on `aws-ecs-svc`: ECS's descriptor, the console's list selectors and the task Logs tab; the
bundle is embedded compressed). Before is the `aws-ecs-svc` entry above.

| | before | after |
|---|---|---|
| file | 13,193,888 B | 13,211,200 B (+17,312 B, +0.1%) |
| packages | 243 | 243 |
| idle resident, median of 3 | 8,608 KB | 8,608 KB (samples 8,672, 8,592, 8,608) |
| after use, once idle | 12,160 KB | 12,672 KB |

The descriptor is static data; nothing is built at start.

## The Go-data take-over removed (2026-12-13, branch `cloud-cleanup`), release-aws, darwin/arm64

`cargo xtask weight doze-aws` on main (6461c33e) and on `cloud-cleanup`: the take-over of the Go module's data folder
goes, and with it its bbolt reader (doze-bolt) and the client's general signed request, which only it used.

| | before | after |
|---|---|---|
| file | 13,227,760 B | 13,194,384 B (-33,376 B, -0.3%) |
| packages | 243 | 242 |
| idle resident, median of 3 | 8,688 KB | 8,640 KB (samples 8,640, 8,640, 8,656) |
| after use, once idle | 12,032 KB | 12,576 KB |

The after-use figure moves from run to run by about this much; nothing that runs after use changed.

## State fixes: one engine handle, Lambda holds, one rule for saves (2026-12-13, branch `cloud-cleanup`), release-aws, darwin/arm64

`cargo xtask weight doze-aws`, after (ECS reset and resume, one container engine handle and marker, Lambda's invocation hold and
per-attempt retries, Lambda told its account and address, and `aws-actor`: one rule for a failed save or a dropped caller).
Before is the Go-data entry above.

| | before | after |
|---|---|---|
| file | 13,211,200 B | 13,361,296 B (+150,096 B, +1.1%) |
| packages | 243 | 244 (+1: `aws-actor`, internal, no new external crate) |
| idle resident, median of 3 | 8,608 KB | 8,544 KB (samples 8,544, 8,576, 8,448) |
| after use, once idle | 12,672 KB | 12,288 KB |

Nothing more is built or started at start: the marker is read once (one small file) only when the services resume, and an engine
is contacted only when it lists one. The bytes are the settle paths of every service (each answer with effects now waits on a task
the service owns) and the marker's list.

## One service driver, the Lab's crate (2026-12-14, branch `cloud-skeleton`), release-aws, darwin/arm64

`cargo xtask weight doze-aws` on main (a50f75a4) and on `cloud-skeleton`, minutes apart: every service's actors behind one
`aws_actor::Driver` (the twenty hand-written loops and data questions deleted), the Lab's fault engine moved from `aws-console`
into its own crate `aws-lab`, and two statuses named.

| | before | after |
|---|---|---|
| file | 13,328,016 B | 13,344,528 B (+16,512 B, one 16 KiB page) |
| packages | 243 | 244 (+1: `aws-lab`, internal, code that was in `aws-console`; no new external crate) |
| idle resident, median of 3 | 8,656 KB | 8,752 KB (samples 8,752, 8,704, 8,784) |
| after use, once idle | 12,688 KB | 12,800 KB |

No line moves. The driver is generic, so each service still gets its own copy of the loop at compile time; the copies it replaced
were the same size, so the file holds. Nothing more is built or started at start.

## The standalone download (2026-12-26, branch `standalone`), release-aws, darwin/arm64

The program people download to run doze-cloud without doze is `doze-aws` built with `--no-default-features`: every service
and the console, without the doze module face. `cargo xtask weight` measures both builds of the same tree.

| | `doze-aws` (what doze runs) | `doze-aws-alone` (the download) |
|---|---|---|
| file | 13,594,928 B | 13,311,568 B (-283,360 B, -2.1%) |
| packages | 244 | 237 (-7: doze-module, doze-module-derive, doze-module-proto, doze-os, hex, minicbor, minicbor-derive) |
| idle resident, median of 3 | 8,864 KB (samples 8,848, 8,976, 8,864) | 8,720 KB (samples 8,736, 8,608, 8,720) |

doze-broker's download also leaves out its console, its schema registry and TLS, which is most of the broker's weight and which a
Kafka client has no need of. Here the console is how a person sees what their program did, and it costs about 100 KB of idle
memory (above, 2026-11-21); TLS is what an SNS https subscription goes out over. So only the module face goes: nobody without
doze can use it, and a program that cannot be a module is a shorter thing to explain.

The new line, `doze-aws-alone`, is doze-aws's own less those seven packages: 30,000,000 B, 303 packages, 16,384 KB idle. No
line of doze-aws moves. The Linux figures are CI's to give.

## The program is doze-cloud (2026-12-26, branch `doze-cloud-name`), release-aws, darwin/arm64

`doze-aws` is `doze-cloud aws` from here on, and the lines are `doze-cloud` and `doze-cloud-alone`; above, the old name stays. New
in the file: the word for the cloud, the reading of the former names, and the second listener on `[::1]`.

| | `doze-cloud` (what doze runs) | `doze-cloud-alone` (the download) |
|---|---|---|
| file | 13,594,960 B (was 13,594,928) | 13,311,632 B (was 13,311,568) |
| packages | 244 (as before) | 237 (as before) |
| idle resident, median of 3 | 8,912 KB (samples 8,928, 8,912, 8,848; was 8,864) | 8,800 KB (samples 8,800, 8,848, 8,800; was 8,720) |

No line moves.
