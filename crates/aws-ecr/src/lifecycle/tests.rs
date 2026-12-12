#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn image(digest: &str, tags: &[&str], pushed_ms: i64) -> Image {
    Image {
        digest: digest.into(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        pushed_ms,
        ..Image::default()
    }
}

fn rule(priority: i64, selection: &str) -> String {
    format!(r#"{{"rulePriority":{priority},"selection":{selection},"action":{{"type":"expire"}}}}"#)
}

fn policy(rules: &[String]) -> Vec<Rule> {
    parse(&format!(r#"{{"rules":[{}]}}"#, rules.join(","))).unwrap()
}

fn digests(out: &[(Image, i64)]) -> Vec<&str> {
    out.iter().map(|(i, _)| i.digest.as_str()).collect()
}

#[test]
fn wrong_policies_are_refused() {
    for text in [
        "not json",
        r#"{"rules":1}"#,
        &format!(
            r#"{{"rules":[{}]}}"#,
            rule(
                1,
                r#"{"tagStatus":"tagged","countType":"imageCountMoreThan","countNumber":1}"#
            )
        ),
        &format!(
            r#"{{"rules":[{}]}}"#,
            rule(
                1,
                r#"{"tagStatus":"untagged","countType":"sinceImagePushed","countNumber":1}"#
            )
        ),
        &format!(
            r#"{{"rules":[{}]}}"#,
            rule(
                1,
                r#"{"tagStatus":"untagged","countType":"imageCountMoreThan","countNumber":0}"#
            )
        ),
        &format!(
            r#"{{"rules":[{},{}]}}"#,
            rule(
                1,
                r#"{"tagStatus":"any","countType":"imageCountMoreThan","countNumber":1}"#
            ),
            rule(
                2,
                r#"{"tagStatus":"untagged","countType":"imageCountMoreThan","countNumber":1}"#
            )
        ),
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
}

#[test]
fn a_count_keeps_the_newest_and_a_lower_priority_never_takes_what_a_higher_picked() {
    let rules = policy(&[
        rule(
            1,
            r#"{"tagStatus":"tagged","tagPrefixList":["prod"],"countType":"imageCountMoreThan","countNumber":1}"#,
        ),
        rule(
            2,
            r#"{"tagStatus":"any","countType":"imageCountMoreThan","countNumber":1}"#,
        ),
    ]);
    let images = [
        image("a", &["prod-1"], 1),
        image("b", &["prod-2"], 2),
        image("c", &["dev"], 3),
        image("d", &[], 4),
    ];
    let out = expiring(&rules, &images, 10);
    assert_eq!(digests(&out), ["a", "c"]);
    assert_eq!(out[1].1, 2);
}

#[test]
fn patterns_and_ages() {
    let rules = policy(&[rule(
        1,
        r#"{"tagStatus":"tagged","tagPatternList":["*-rc*"],"countType":"sinceImagePushed","countUnit":"days","countNumber":2}"#,
    )]);
    let images = [
        image("old", &["1.0-rc1"], 0),
        image("new", &["1.1-rc1"], 2 * DAY_MS),
        image("rel", &["1.0"], 0),
    ];
    assert_eq!(digests(&expiring(&rules, &images, 3 * DAY_MS)), ["old"]);
}

#[test]
fn a_manifest_an_index_names_is_kept() {
    let rules = policy(&[rule(
        1,
        r#"{"tagStatus":"untagged","countType":"imageCountMoreThan","countNumber":1}"#,
    )]);
    let mut index = image("idx", &["v1"], 5);
    index.children = vec!["child-a".into(), "child-b".into()];
    let images = [
        index,
        image("child-a", &[], 1),
        image("child-b", &[], 2),
        image("loose-1", &[], 3),
        image("loose-2", &[], 4),
    ];
    assert_eq!(digests(&expiring(&rules, &images, 10)), ["loose-1"]);
}
