//! The parts of `cargo xtask mac-check` (`mac_check.rs` runs them): what each of CI's macOS jobs was, until CI had none.
//! `.githooks/pre-push` asks for them by the planner's list (`MAC_CHECKS` in `tools/ci-plan/decide.ts`), which a test
//! below holds these to.

use std::process::Command;

/// One part: the CI job it stands in for, and the program with its arguments (`{tmp}` is a folder deleted after the run)
/// and settings.
pub(crate) struct Part {
    pub(crate) job: &'static str,
    pub(crate) program: &'static str,
    pub(crate) args: &'static [&'static str],
    pub(crate) env: &'static [(&'static str, &'static str)],
    /// How the planner's names narrow it, when it can be run for some of them.
    pub(crate) narrow: Option<Narrow>,
}

/// How the planner's names narrow a part: the variable its script reads them from, what stands before each, and what is
/// set beside them.
pub(crate) struct Narrow {
    names: &'static str,
    before: &'static str,
    also: Option<(&'static str, &'static str)>,
}

impl Narrow {
    pub(crate) fn env(&self, names: &[&str]) -> Vec<(&'static str, String)> {
        let list: Vec<String> = names
            .iter()
            .map(|n| format!("{}{n}", self.before))
            .collect();
        let also = self.also.map(|(name, value)| (name, value.to_owned()));
        std::iter::once((self.names, list.join(" ")))
            .chain(also)
            .collect()
    }
}

/// A program a part drives, asked for before anything is built: no script then installs one unasked, and no test fails
/// for one half an hour in. It is run, not looked up: a version manager's shim is on `PATH` and does not run until a
/// version is chosen.
pub(crate) struct Need {
    /// The part, or `part:name`, that drives it: a run that does not get there does not need it.
    pub(crate) word: &'static str,
    pub(crate) tool: &'static str,
    /// What it is run with to see that it answers.
    args: &'static [&'static str],
    /// A variable that names the program by its path instead.
    named_by: Option<&'static str>,
    /// Who needs it, and how to get it.
    pub(crate) how: &'static str,
}

impl Need {
    pub(crate) fn answers(&self) -> bool {
        let named = self
            .named_by
            .and_then(std::env::var_os)
            .filter(|p| !p.is_empty());
        Command::new(named.unwrap_or_else(|| self.tool.into()))
            .args(self.args)
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

pub(crate) const PARTS: &[Part] = &[
    // Lint and tests, with every tool they drive required.
    Part {
        job: "macos-check",
        program: ".github/ci/check.sh",
        args: &[],
        env: &[("CI_PLATFORM_ONLY", "true"), ("DOZE_REQUIRE_TOOLS", "1")],
        narrow: Some(Narrow {
            names: "CI_CRATES",
            before: "-p ",
            also: Some(("CI_SCOPE", "crates")),
        }),
    },
    // The aws module booted as doze boots it, answering the real aws CLI.
    Part {
        job: "macos-modules",
        program: ".github/ci/modules.sh",
        args: &["aarch64-apple-darwin"],
        env: &[],
        narrow: None,
    },
];

/// ci.yml's `env:`, so that a warning fails a build here as it does there.
pub(crate) const CI_ENV: &[(&str, &str)] = &[
    ("RUSTFLAGS", "-D warnings"),
    ("CARGO_PROFILE_DEV_DEBUG", "0"),
    ("CARGO_PROFILE_TEST_DEBUG", "0"),
];

/// What the scripts are narrowed with.
pub(crate) const NARROWING: &[&str] = &["CI_SCOPE", "CI_CRATES"];

pub(crate) const NEEDS: &[Need] = &[
    Need {
        word: "macos-modules",
        tool: "aws",
        args: &["--version"],
        named_by: None,
        how: "the module's test drives it: `brew install awscli`",
    },
    // Node itself is under test here, not JavaScript: how its own streams queue what a handler writes to a pipe. bun
    // cannot stand in for it.
    Need {
        word: "macos-check:aws-lambda",
        tool: "node",
        args: &["--version"],
        named_by: Some("DOZE_LAMBDA_NODE"),
        how: "aws-lambda's tests run a nodejs22.x function on it: choose Node 22 in your version manager, or name one for \
              this run alone, DOZE_LAMBDA_NODE=/path/to/node (with proto, the path is what `proto install node 22 && \
              proto bin node 22` prints)",
    },
    Need {
        word: "macos-check",
        tool: "python3",
        args: &["--version"],
        named_by: None,
        how: "the Lambda tests run python functions on it: `xcode-select --install`",
    },
    Need {
        word: "macos-check",
        tool: "zip",
        args: &["-v"],
        named_by: None,
        how: "the console's tests pack functions with it: macOS ships it in /usr/bin",
    },
    Need {
        word: "macos-check",
        tool: "curl",
        args: &["--version"],
        named_by: None,
        how: "the tests drive it: macOS ships it in /usr/bin",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> String {
        std::fs::read_to_string(format!("{}/../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The hook asks for the stamp by the planner's list, so a part the planner names must be one that runs here.
    #[test]
    fn the_parts_are_the_ones_the_planner_asks_for() {
        let planner = read("tools/ci-plan/decide.ts");
        let list = planner
            .split_once("export const MAC_CHECKS = [")
            .and_then(|(_, rest)| rest.split_once(']'))
            .unwrap()
            .0;
        let mut asked: Vec<&str> = list
            .split(',')
            .map(|n| n.trim().trim_matches('"'))
            .collect();
        let mut run: Vec<&str> = PARTS.iter().map(|p| p.job).collect();
        asked.sort_unstable();
        run.sort_unstable();
        assert_eq!(asked, run);
    }

    #[test]
    fn every_script_is_there_and_builds_with_cis_settings() {
        for part in PARTS.iter().filter(|p| p.program != "cargo") {
            let script = read(part.program);
            assert!(script.starts_with("#!"), "{}", part.program);
            let mac_only = part.env.contains(&("CI_PLATFORM_ONLY", "true"));
            assert_eq!(
                mac_only,
                script.contains("CI_PLATFORM_ONLY"),
                "{}",
                part.program
            );
        }
        let ci = read(".github/workflows/ci.yml");
        for (name, value) in CI_ENV {
            assert!(ci.contains(&format!("\n  {name}: {value}\n")), "{name}");
        }
    }

    /// Every `CI_` setting a script reads is one a part sets or `run_part` clears, so the caller's own narrows nothing; and
    /// what a part is narrowed with is something its script reads.
    #[test]
    fn a_script_is_narrowed_by_its_part_alone() {
        for part in PARTS {
            let script = read(part.program);
            for word in script.split(|c: char| !(c.is_ascii_uppercase() || c == '_')) {
                if word.starts_with("CI_") && word.len() > 3 {
                    assert!(
                        NARROWING.contains(&word) || word == "CI_PLATFORM_ONLY",
                        "{} reads {word}",
                        part.program
                    );
                }
            }
            for (name, _) in part.narrow.iter().flat_map(|n| n.env(&["a"])) {
                assert!(
                    script.contains(name),
                    "{} does not read {name}",
                    part.program
                );
            }
        }
    }

    #[test]
    fn check_is_narrowed_to_crates_as_cis_plan_narrowed_it() {
        let check = PARTS.iter().find(|p| p.job == "macos-check").unwrap();
        assert_eq!(
            check.narrow.as_ref().unwrap().env(&["a", "b"]),
            [
                ("CI_CRATES", "-p a -p b".to_owned()),
                ("CI_SCOPE", "crates".to_owned())
            ]
        );
    }

    #[test]
    fn a_need_is_met_by_a_program_that_runs() {
        let need = |tool| Need {
            word: "macos-check",
            tool,
            args: &["--version"],
            named_by: None,
            how: "",
        };
        assert!(need("cargo").answers());
        assert!(!need("doze-no-such-program").answers());
    }
}
