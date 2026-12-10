//! Email addresses as SES reads them: `Name <user@example.com>` or a bare address, the domain of one, the mailbox simulator's
//! addresses, and the glob patterns the relay's allowlist is written in.

/// The domain the mailbox simulator answers for.
pub(crate) const SIMULATOR: &str = "simulator.amazonses.com";

/// The address inside `text`: what is between `<` and `>` when there are angle brackets, else the whole text trimmed.
pub(crate) fn bare(text: &str) -> String {
    let t = text.trim();
    match (t.rfind('<'), t.rfind('>')) {
        (Some(open), Some(close)) if open < close => {
            t.get(open + 1..close).unwrap_or_default().trim().to_owned()
        }
        _ => t.to_owned(),
    }
}

/// The display name of `text`, when it has one (`Name <user@example.com>`), without quotes.
pub(crate) fn display_name(text: &str) -> Option<String> {
    let t = text.trim();
    let open = t.rfind('<')?;
    let name = t.get(..open)?.trim().trim_matches('"').trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The domain of an address, lower case.
pub(crate) fn domain(address: &str) -> String {
    bare(address)
        .rsplit_once('@')
        .map(|(_, d)| d.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether `text` is an address SES would take: a local part and a domain with a dot, no spaces, ASCII or not.
pub(crate) fn valid(text: &str) -> bool {
    let a = bare(text);
    let Some((local, dom)) = a.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && dom.contains('.')
        && !dom.starts_with('.')
        && !dom.ends_with('.')
        && !a
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>' || c == ',')
}

/// What the mailbox simulator does with `address`, when it is one of its addresses. A label after `+` is ignored, as SES does
/// (`bounce+run42@simulator.amazonses.com`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Simulated {
    Success,
    Bounce,
    OutOfOffice,
    Complaint,
    SuppressionList,
}

pub(crate) fn simulated(address: &str) -> Option<Simulated> {
    let a = bare(address).to_ascii_lowercase();
    let (local, dom) = a.rsplit_once('@')?;
    if dom != SIMULATOR {
        return None;
    }
    let base = local.split('+').next().unwrap_or(local);
    match base {
        "success" => Some(Simulated::Success),
        "bounce" => Some(Simulated::Bounce),
        "ooto" => Some(Simulated::OutOfOffice),
        "complaint" => Some(Simulated::Complaint),
        "suppressionlist" => Some(Simulated::SuppressionList),
        _ => None,
    }
}

/// Whether `address` matches `pattern`, case-insensitively: `*` is any run of characters, `?` any one.
pub(crate) fn glob(pattern: &str, address: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let a: Vec<char> = bare(address).to_lowercase().chars().collect();
    let (mut pi, mut ai) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ai < a.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some(pi);
                mark = ai;
                pi += 1;
            }
            Some(c) if *c == '?' || Some(c) == a.get(ai) => {
                pi += 1;
                ai += 1;
            }
            _ => match star {
                Some(s) => {
                    pi = s + 1;
                    mark += 1;
                    ai = mark;
                }
                None => return false,
            },
        }
    }
    p.get(pi..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_with_or_without_a_name() {
        assert_eq!(bare("Ann <ann@example.com>"), "ann@example.com");
        assert_eq!(bare(" ann@example.com "), "ann@example.com");
        assert_eq!(
            display_name("\"Ann B\" <ann@example.com>").as_deref(),
            Some("Ann B")
        );
        assert_eq!(domain("Ann <ann@Example.COM>"), "example.com");
        assert!(valid("ann@example.com"));
        assert!(!valid("ann@example"));
        assert!(!valid("ann example.com"));
    }

    #[test]
    fn the_simulator_ignores_labels_and_case() {
        assert_eq!(
            simulated("bounce+x1@simulator.amazonses.com"),
            Some(Simulated::Bounce)
        );
        assert_eq!(
            simulated("Success@Simulator.AmazonSES.com"),
            Some(Simulated::Success)
        );
        assert_eq!(simulated("bounce@example.com"), None);
        assert_eq!(simulated("other@simulator.amazonses.com"), None);
    }

    #[test]
    fn globs_match_whole_addresses() {
        assert!(glob("*@example.com", "Ann <ann@example.com>"));
        assert!(glob("me+*@gmail.com", "me+test@gmail.com"));
        assert!(!glob("*@example.com", "ann@example.org"));
        assert!(glob("a?n@*", "ann@x.io"));
        assert!(!glob("ann@x.io", "ann@x.iox"));
    }
}
