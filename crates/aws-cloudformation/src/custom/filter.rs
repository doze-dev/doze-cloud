//! `BucketDeployment`'s `Exclude` and `Include` filters, as the CDK's handler gives them to `aws s3 sync`: every `--exclude`, then
//! every `--include`, applied in that order to each file's path under the source, the last filter that matches deciding (so an
//! include wins over an exclude). A file no filter matches is included. A pattern is the AWS CLI's: Python's `fnmatch`, where `*`
//! matches any run of characters (`/` too), `?` one character, and `[seq]` / `[!seq]` one character in or not in the set.

use serde_json::Value;

/// The filters of a deployment, in the order the CLI applies them: `true` for an include.
pub(super) fn filters(p: &Value) -> Vec<(bool, Vec<char>)> {
    let list = |key: &str| {
        p.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.chars().collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let mut out: Vec<(bool, Vec<char>)> = list("Exclude").into_iter().map(|f| (false, f)).collect();
    out.extend(list("Include").into_iter().map(|f| (true, f)));
    out
}

/// Whether the file at `path` (relative to the source) is synced.
pub(super) fn included(filters: &[(bool, Vec<char>)], path: &str) -> bool {
    let s: Vec<char> = path.chars().collect();
    filters
        .iter()
        .rev()
        .find(|(_, pat)| matches(pat, &s))
        .is_none_or(|(include, _)| *include)
}

/// Whether `pat` matches all of `s`: `*` by backtracking to the last star (linear in practice, never exponential).
fn matches(pat: &[char], s: &[char]) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        if pat.get(p) == Some(&'*') {
            star = Some((p, i));
            p += 1;
            continue;
        }
        if let Some(next) = s.get(i).and_then(|c| one(pat, p, *c)) {
            p = next;
            i += 1;
        } else if let Some((sp, si)) = star {
            p = sp + 1;
            i = si + 1;
            star = Some((sp, si + 1));
        } else {
            return false;
        }
    }
    pat.get(p..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}

/// Where the pattern goes on if its element at `p` matches `c`.
fn one(pat: &[char], p: usize, c: char) -> Option<usize> {
    match pat.get(p)? {
        '?' => Some(p + 1),
        '[' => match class(pat, p) {
            Some((end, hit)) => hit(c).then_some(end),
            None => (c == '[').then_some(p + 1),
        },
        x => (*x == c).then_some(p + 1),
    }
}

/// The set opened at `p`: where the pattern goes on after it, and the test. `None` when it is never closed (`[` is then itself).
fn class(pat: &[char], p: usize) -> Option<(usize, impl Fn(char) -> bool + '_)> {
    let mut j = p + 1;
    let negate = pat.get(j) == Some(&'!');
    if negate {
        j += 1;
    }
    let start = j;
    // A `]` first in the set is one of its characters.
    if pat.get(j) == Some(&']') {
        j += 1;
    }
    while pat.get(j)? != &']' {
        j += 1;
    }
    let body = pat.get(start..j)?;
    let hit = move |c: char| {
        let mut k = 0;
        let mut found = false;
        while let Some(&a) = body.get(k) {
            if body.get(k + 1) == Some(&'-')
                && let Some(&b) = body.get(k + 2)
            {
                found |= a <= c && c <= b;
                k += 3;
            } else {
                found |= a == c;
                k += 1;
            }
        }
        found != negate
    };
    Some((j + 1, hit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sync(p: &Value, path: &str) -> bool {
        included(&filters(p), path)
    }

    #[test]
    fn the_last_matching_filter_decides_and_includes_come_last() {
        let p = json!({"Exclude": ["*"], "Include": ["*.html", "assets/*"]});
        assert!(sync(&p, "index.html"));
        assert!(sync(&p, "docs/deep/page.html"), "* crosses /");
        assert!(sync(&p, "assets/app.js"));
        assert!(!sync(&p, "README.md"));
        let p = json!({"Exclude": ["*.map", "tmp/*"]});
        assert!(!sync(&p, "app.js.map"));
        assert!(!sync(&p, "tmp/x"));
        assert!(sync(&p, "app.js"));
        assert!(sync(&json!({}), "anything"));
    }

    #[test]
    fn a_pattern_is_fnmatch() {
        let m = |pat: &str, s: &str| {
            matches(
                &pat.chars().collect::<Vec<_>>(),
                &s.chars().collect::<Vec<_>>(),
            )
        };
        assert!(m("file?.txt", "file1.txt"));
        assert!(!m("file?.txt", "file10.txt"));
        assert!(m("[abc]*", "b.js"));
        assert!(!m("[!abc]*", "b.js"));
        assert!(m("[a-c]x", "bx"));
        assert!(m("[]]", "]"));
        assert!(m("[x", "[x"), "an unclosed set is itself");
        assert!(m("*a*b*c*", "zzazzbzzczz"));
        assert!(!m("*a*b*c", "zzazzbzzczz"));
        assert!(m("**", ""));
        assert!(!m(&"*a".repeat(30), &"a".repeat(29)));
    }
}
