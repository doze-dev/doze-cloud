//! A string that matches a model's pattern, made from the pattern itself: for an id whose shape the pattern fixes (`^mi-\w{17}$`,
//! `(^i-(\w{8}|\w{17})$)`, `^[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}::...`). It reads the subset of regex syntax the AWS models use
//! (literals, classes, escapes, groups, alternation, quantifiers, anchors; a lookaround is skipped) and picks characters from a
//! generator seeded by the record, so two records get different ids. Whatever it makes is checked with the real matcher after.

/// One piece of a parsed pattern.
#[derive(Debug, Clone)]
enum Node {
    /// One character from these ranges (inclusive); `negated` means any character outside them.
    Class(Vec<(char, char)>, bool),
    /// Alternatives, each a sequence.
    Group(Vec<Vec<Node>>),
    Repeat(Box<Node>, u32, Option<u32>),
    Empty,
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

const WORD: &[(char, char)] = &[('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')];
const DIGIT: &[(char, char)] = &[('0', '9')];

impl Parser<'_> {
    fn alternatives(&mut self, depth: u32) -> Option<Vec<Vec<Node>>> {
        let mut alts = vec![Vec::new()];
        while let Some(&c) = self.chars.peek() {
            match c {
                ')' => break,
                '|' => {
                    self.chars.next();
                    alts.push(Vec::new());
                }
                _ => {
                    let node = self.item(depth)?;
                    alts.last_mut()?.push(node);
                }
            }
        }
        Some(alts)
    }

    fn item(&mut self, depth: u32) -> Option<Node> {
        let atom = self.atom(depth)?;
        let (min, max) = match self.chars.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => return self.braces(atom),
            _ => return Some(atom),
        };
        self.chars.next();
        if self.chars.peek() == Some(&'?') {
            self.chars.next(); // lazy: the same strings
        }
        Some(Node::Repeat(Box::new(atom), min, max))
    }

    fn braces(&mut self, atom: Node) -> Option<Node> {
        self.chars.next();
        let body: String = self.chars.by_ref().take_while(|c| *c != '}').collect();
        let (min, max) = match body.split_once(',') {
            Some((a, "")) => (a.trim().parse().ok()?, None),
            Some((a, b)) => (a.trim().parse().ok()?, Some(b.trim().parse().ok()?)),
            None => {
                let n = body.trim().parse().ok()?;
                (n, Some(n))
            }
        };
        Some(Node::Repeat(Box::new(atom), min, max))
    }

    fn atom(&mut self, depth: u32) -> Option<Node> {
        if depth > 20 {
            return None;
        }
        Some(match self.chars.next()? {
            '^' | '$' => Node::Empty,
            '.' => Node::Class(vec![('a', 'z')], false),
            '[' => self.class(depth)?,
            '\\' => self.escape(),
            '(' => self.group(depth)?,
            c => Node::Class(vec![(c, c)], false),
        })
    }

    fn group(&mut self, depth: u32) -> Option<Node> {
        let mut look = false;
        if self.chars.peek() == Some(&'?') {
            self.chars.next();
            match self.chars.next()? {
                ':' => {}
                '=' | '!' | '<' => look = true,
                _ => return None,
            }
        }
        let alts = self.alternatives(depth + 1)?;
        if self.chars.next()? != ')' {
            return None;
        }
        Some(if look { Node::Empty } else { Node::Group(alts) })
    }

    fn escape(&mut self) -> Node {
        match self.chars.next() {
            Some('d') => Node::Class(DIGIT.to_vec(), false),
            Some('w') => Node::Class(WORD.to_vec(), false),
            Some('s') => Node::Class(vec![(' ', ' ')], false),
            Some('D' | 'W' | 'S') => Node::Class(vec![('-', '-')], false),
            Some('b' | 'B' | 'A' | 'z' | 'Z') => Node::Empty,
            Some('p') => {
                self.skip_braced();
                Node::Class(vec![('a', 'z')], false)
            }
            Some('P') => {
                self.skip_braced();
                Node::Class(DIGIT.to_vec(), false)
            }
            Some(c) => {
                let c = self.coded(c);
                Node::Class(vec![(c, c)], false)
            }
            None => Node::Empty,
        }
    }

    fn skip_braced(&mut self) {
        if self.chars.peek() == Some(&'{') {
            self.chars.by_ref().take_while(|c| *c != '}').for_each(drop);
        } else {
            self.chars.next();
        }
    }

    /// The character an escape names: `\u` and four hex digits, `\u{2F}`, `\x2F`, `\n`, or the character itself.
    fn coded(&mut self, c: char) -> char {
        let hex = |s: &str| u32::from_str_radix(s, 16).ok().and_then(char::from_u32);
        match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'u' | 'x' if self.chars.peek() == Some(&'{') => {
                self.chars.next();
                let s: String = self.chars.by_ref().take_while(|c| *c != '}').collect();
                hex(&s).unwrap_or('a')
            }
            'u' | 'x' => {
                let n = if c == 'u' { 4 } else { 2 };
                let s: String = self.chars.by_ref().take(n).collect();
                hex(&s).unwrap_or('a')
            }
            other => other,
        }
    }

    fn class(&mut self, depth: u32) -> Option<Node> {
        if depth > 20 {
            return None;
        }
        let negated = self.chars.peek() == Some(&'^');
        if negated {
            self.chars.next();
        }
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let c = self.chars.next()?;
            match c {
                ']' if !first => break,
                '[' => {
                    if let Node::Class(inner, _) = self.class(depth + 1)? {
                        ranges.extend(inner);
                    }
                }
                '\\' => {
                    if let Node::Class(inner, false) = self.escape() {
                        ranges.extend(inner);
                    }
                }
                c if self.chars.peek() == Some(&'-') => {
                    self.chars.next();
                    match self.chars.peek() {
                        Some(']') | None => ranges.extend([(c, c), ('-', '-')]),
                        Some(_) => {
                            let mut end = self.chars.next()?;
                            if end == '\\' {
                                let e = self.chars.next()?;
                                end = self.coded(e);
                            }
                            ranges.push((c, end));
                        }
                    }
                }
                c => ranges.push((c, c)),
            }
            first = false;
        }
        Some(Node::Class(ranges, negated))
    }
}

/// A small generator, seeded per record.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// How `variant` reads a quantifier: 0 the fewest (at least one where none is allowed but more are), 1 one more, 2 the fewest
/// exactly.
fn count(min: u32, max: Option<u32>, variant: u32, stretch: u32) -> u32 {
    let want = match variant {
        0 => min.max(1),
        1 => min.max(1) + 1,
        _ => min,
    };
    max.map_or(want.max(stretch), |m| want.max(stretch).min(m))
        .min(min.max(64).max(stretch))
}

fn emit(node: &Node, rng: &mut Rng, (variant, stretch): (u32, u32), out: &mut String) {
    match node {
        Node::Empty => {}
        Node::Class(ranges, false) => {
            let total: u64 = ranges
                .iter()
                .map(|(a, b)| u64::from(*b as u32).saturating_sub(u64::from(*a as u32)) + 1)
                .sum();
            let mut at = if total == 0 { 0 } else { rng.next() % total };
            for (a, b) in ranges {
                let span = u64::from(*b as u32).saturating_sub(u64::from(*a as u32)) + 1;
                if at < span {
                    let code = u32::try_from(u64::from(*a as u32) + at).unwrap_or(97);
                    out.push(char::from_u32(code).unwrap_or('a'));
                    return;
                }
                at -= span;
            }
        }
        Node::Class(ranges, true) => {
            let outside = "abcxyz019"
                .chars()
                .find(|c| !ranges.iter().any(|(a, b)| a <= c && c <= b));
            out.push(outside.unwrap_or('~'));
        }
        Node::Group(alts) => {
            let n = alts.len().max(1);
            let pick = usize::try_from(variant).unwrap_or(0) / 3 % n;
            for item in alts.get(pick).into_iter().flatten() {
                emit(item, rng, (variant, stretch), out);
            }
        }
        Node::Repeat(inner, min, max) => {
            for _ in 0..count(*min, *max, variant % 3, stretch) {
                emit(inner, rng, (variant, stretch), out);
            }
        }
    }
}

/// A string `pattern` may match, the `variant`th way of reading it (0 first), each repetition made at least `stretch` long where it
/// may be (for a member with a least length); `None` when the pattern is outside the subset.
pub(super) fn make(pattern: &str, seed: u64, variant: u32, stretch: u32) -> Option<String> {
    let mut parser = Parser {
        chars: pattern.chars().peekable(),
    };
    let alts = parser.alternatives(0)?;
    if parser.chars.next().is_some() {
        return None;
    }
    let mut rng = Rng(seed | 1);
    let mut out = String::new();
    emit(&Node::Group(alts), &mut rng, (variant, stretch), &mut out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_make_strings_they_match() {
        assert_eq!(make("^mw-[0-9]{3}$", 7, 0, 0).map(|s| s.len()), Some(6));
        assert!(make("^mw-[0-9]{3}$", 7, 0, 0).unwrap().starts_with("mw-"));
        let i = make(r"(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)", 3, 0, 0).unwrap();
        assert!(i.starts_with("i-") && i.len() == 10, "{i}");
        let t = make(
            "[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}(::MODULE){0,1}",
            9,
            0,
            0,
        )
        .unwrap();
        assert_eq!(t.split("::").count(), 4, "{t}");
        assert_eq!(
            make(r"^[[0-9]]+$", 5, 0, 0).map(|s| s.chars().all(|c| c.is_ascii_digit())),
            Some(true)
        );
        assert_eq!(make(r"\x2F\u{2F}", 1, 0, 0).as_deref(), Some("//"));
        assert_ne!(make("[a-f0-9]{12}", 1, 0, 0), make("[a-f0-9]{12}", 2, 0, 0));
    }
}
