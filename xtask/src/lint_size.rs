//! The file-size gate: every `.rs` file stays under a line limit, and is named for what it holds. A file is split by what it
//! holds, never to get under the limit, so a name that only says "the rest of another file" (`check_more.rs`, `extras.rs`,
//! `table_b.rs`, `part2.rs`, `r4.rs`) is refused: such a part goes back into its file, or is split by concept and named for it.
//! The console's sources and specs (`console/apps`, `console/packages`) are held to the same names, with `-` between words as
//! well as `_` (`edits-a.tsx`, `resource-shots-2.ts` are refused); their sizes are the console's own lint's.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Past this a file is listed (not failed): a reminder to look at whether it still holds one concept.
const SOFT: usize = 700;
const HARD: usize = 1000;

/// Words that only mean overflow, refused alone or as the end of a name (`more.rs`, `check_more.rs`). The same rule as doze's.
const OVERFLOW_WORDS: &[&str] = &["more", "extras", "other", "misc"];

/// Refused only as the end of a name (`lab_once_rest`, `list_second`, `table_a`, `edits-c`): alone, `rest` is the REST protocol.
/// A last word of one letter is refused as well (`edits-c`), as a last word that is only a number is (`shots-2`).
const OVERFLOW_ENDINGS: &[&str] = &["rest", "second"];

/// Where the console's sources and specs are: their names are checked, by the same rule.
const NAMED: [&str; 2] = ["console/apps", "console/packages"];

/// Dependencies, build output, generated types and recorded results under `NAMED`: not named by us.
const SKIP_NAMED: [&str; 7] = [
    "node_modules",
    "dist",
    "web-dist",
    "types",
    "test-results",
    "playwright-report",
    "data",
];

/// A file and its length in lines.
#[derive(Debug, PartialEq, Eq)]
struct Sized {
    path: PathBuf,
    lines: usize,
}

pub(crate) fn run(args: Vec<String>) -> ExitCode {
    let Some((soft, hard)) = parse_limits(&args) else {
        eprintln!("xtask lint-size: usage: lint-size [--soft N] [--hard N]");
        return ExitCode::from(2);
    };
    let root = Path::new(".");
    let mut files = Vec::new();
    for dir in ["crates", "xtask", "codegen"] {
        if let Err(e) = collect(&root.join(dir), &mut files) {
            eprintln!("xtask lint-size: reading {dir}: {e}");
            return ExitCode::FAILURE;
        }
    }
    files.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.path.cmp(&b.path)));
    let mut console = Vec::new();
    for dir in NAMED {
        if let Err(e) = names(&root.join(dir), &mut console) {
            eprintln!("xtask lint-size: reading {dir}: {e}");
            return ExitCode::FAILURE;
        }
    }
    let sized = report(&files, soft, hard);
    let misnamed: Vec<_> = console.iter().filter(|p| misnamed(p)).collect();
    for path in &misnamed {
        println!(
            "FAIL  {}  (named as part of another file: merge it back, or split by concept and name it for what it holds)",
            path.display()
        );
    }
    if misnamed.is_empty() {
        sized
    } else {
        ExitCode::FAILURE
    }
}

/// Every source file (`.ts`, `.tsx`, `.js`, `.css`) under `dir`, skipping what is not named by us.
fn names(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !SKIP_NAMED.contains(&name) {
                names(&path, out)?;
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["ts", "tsx", "js", "css"].contains(&e))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn parse_limits(args: &[String]) -> Option<(usize, usize)> {
    let (mut soft, mut hard) = (SOFT, HARD);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next()?.parse().ok()?;
        match flag.as_str() {
            "--soft" => soft = value,
            "--hard" => hard = value,
            _ => return None,
        }
    }
    (soft <= hard).then_some((soft, hard))
}

fn report(files: &[Sized], soft: usize, hard: usize) -> ExitCode {
    let over: Vec<_> = files.iter().filter(|f| f.lines > hard).collect();
    for f in files.iter().filter(|f| f.lines > soft && f.lines <= hard) {
        println!(
            "note  {:>4} lines  {}  (over {soft}: does it still hold one concept?)",
            f.lines,
            f.path.display()
        );
    }
    for f in &over {
        println!(
            "FAIL  {:>4} lines  {}  (over the limit of {hard})",
            f.lines,
            f.path.display()
        );
    }
    let misnamed: Vec<_> = files.iter().filter(|f| misnamed(&f.path)).collect();
    for f in &misnamed {
        println!(
            "FAIL  {}  (named as part of another file: merge it back, or split by concept and name it for what it holds)",
            f.path.display()
        );
    }
    println!(
        "lint-size: {} files, {} over {hard} lines, {} named as a part",
        files.len(),
        over.len(),
        misnamed.len()
    );
    if over.is_empty() && misnamed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Whether a file's name says it is part of another file (`check_more.rs`, `part2.rs`, `r4.rs`, `edits-a.tsx`, `shots-2.ts`) rather
/// than what it holds. Words are split at `_` and `-`; a last word that is only a number is a part too.
fn misnamed(path: &Path) -> bool {
    // A `mod.rs` is named by its folder; `page.test.ts` by `page`.
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.split('.').next().unwrap_or(s));
    let stem = match stem {
        Some("mod") => path
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str()),
        other => other,
    };
    let Some(stem) = stem else {
        return false;
    };
    let numbered = |word: &str, prefix: &str| {
        word.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let part = |word: &str| numbered(word, "part") || numbered(word, "r");
    if OVERFLOW_WORDS.contains(&stem) || part(stem) {
        return true;
    }
    stem.rsplit_once(['_', '-']).is_some_and(|(_, last)| {
        OVERFLOW_WORDS.contains(&last)
            || OVERFLOW_ENDINGS.contains(&last)
            || part(last)
            || (last.len() == 1 && last.bytes().all(|b| b.is_ascii_alphabetic()))
            || (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Collects every `.rs` file under `dir`, skipping build output and fuzz corpora.
fn collect(dir: &Path, out: &mut Vec<Sized>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            let skip = matches!(
                path.file_name().and_then(|n| n.to_str()),
                Some("target" | "corpus" | "artifacts")
            );
            if !skip {
                collect(&path, out)?;
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = fs::read_to_string(&path)?;
            // Generated tables and constants are not split by responsibility; `xtask codegen --check` is their gate.
            if text
                .lines()
                .next()
                .is_some_and(|l| l.contains("@generated"))
            {
                continue;
            }
            out.push(Sized {
                path,
                lines: text.lines().count(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(lines: usize) -> Sized {
        Sized {
            path: PathBuf::from("a.rs"),
            lines,
        }
    }

    #[test]
    fn limits_default_and_override() {
        assert_eq!(parse_limits(&[]), Some((SOFT, HARD)));
        let args = ["--soft", "10", "--hard", "20"].map(String::from);
        assert_eq!(parse_limits(&args), Some((10, 20)));
    }

    #[test]
    fn bad_limits_are_refused() {
        for args in [
            &["--hard"][..],
            &["--hard", "x"],
            &["--nope", "1"],
            &["--soft", "9", "--hard", "3"],
        ] {
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            assert_eq!(parse_limits(&args), None, "{args:?}");
        }
    }

    #[test]
    fn a_name_that_says_part_of_another_file_is_refused() {
        for name in [
            "check_more",
            "more",
            "other",
            "misc",
            "iam_other",
            "extras",
            "model_extras",
            "lab_once_rest",
            "list_second",
            "table_a",
            "table_b",
            "part2",
            "codes_part3",
            "r4",
            "fixes_r12",
        ] {
            assert!(
                misnamed(Path::new(&format!("crates/x/src/{name}.rs"))),
                "{name}"
            );
        }
    }

    #[test]
    fn a_name_for_a_concept_is_legal() {
        for name in [
            "v2",
            "sigv2",
            "apigwv2",
            "rest",
            "restore",
            "others",
            "second",
            "more_tables",
            "rest_api",
            "parts",
            "part",
            "r",
            "rds",
            "rx",
            "s3",
            "b64",
            "a",
            "kinesis_data",
            "ecr",
            "routes_b2",
            "mod",
            "lib",
        ] {
            assert!(
                !misnamed(Path::new(&format!("crates/x/src/{name}.rs"))),
                "{name}"
            );
        }
        assert!(misnamed(Path::new("./crates/aws-sqs/src/extras.rs")));
        assert!(misnamed(Path::new("crates/x/src/more/mod.rs")));
        assert!(!misnamed(Path::new("crates/x/src/rest/mod.rs")));
    }

    #[test]
    fn a_console_file_named_as_a_part_is_refused() {
        for path in [
            "console/apps/aws/src/pages/resources/s3/edits-a.tsx",
            "console/apps/aws/src/pages/resources/s3/edits-c.tsx",
            "console/apps/aws/e2e/resource-shots-2.ts",
            "console/packages/ui/src/table-more.tsx",
            "crates/x/src/codes_2.rs",
        ] {
            assert!(misnamed(Path::new(path)), "{path}");
        }
        for path in [
            "console/apps/aws/src/pages/resources/s3/bucket-page.tsx",
            "console/apps/aws/src/api/aws-s3.ts",
            "console/apps/aws/src/pages/v2.tsx",
            "console/apps/aws/e2e/resource-shots.ts",
        ] {
            assert!(!misnamed(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn the_console_sources_are_named_by_the_same_rule() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut named = Vec::new();
        for dir in NAMED {
            names(&root.join(dir), &mut named).unwrap();
        }
        assert!(named.len() > 100, "the console's sources were not found");
        let misnamed: Vec<_> = named.iter().filter(|p| misnamed(p)).collect();
        assert!(misnamed.is_empty(), "{misnamed:?}");
    }

    #[test]
    fn only_a_file_over_the_limit_fails() {
        assert_eq!(
            report(&[file(100), file(999)], 700, 1000),
            ExitCode::SUCCESS
        );
        assert_eq!(report(&[file(1000)], 700, 1000), ExitCode::SUCCESS);
        assert_eq!(report(&[file(1001)], 700, 1000), ExitCode::FAILURE);
    }
}
