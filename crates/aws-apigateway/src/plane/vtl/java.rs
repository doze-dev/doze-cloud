//! The Java 8 methods of `String`, `List` and `Map` that `methods` does not answer itself, as their Javadoc defines them. Indexes
//! count characters (Java counts UTF-16 units: the two differ only past the Basic Multilingual Plane).

use serde_json::{Map, Value};

use super::eval::{num, text_of};
use super::parse::Error;

type R<T> = Result<T, Error>;

fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::Null)
}

fn arg_text(args: &[Value], i: usize) -> String {
    text_of(&arg(args, i))
}

fn index(args: &[Value], i: usize) -> Option<usize> {
    args.get(i).map(|v| num(v).max(0.0) as usize)
}

/// The character index of byte offset `at` of `s`.
fn chars_to(s: &str, at: usize) -> i64 {
    i64::try_from(s.get(..at).map_or(0, |p| p.chars().count())).unwrap_or(-1)
}

/// The byte offset of character `n` of `s` (its length past the end).
fn byte_at(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map_or(s.len(), |(b, _)| b)
}

/// `String.split(regex[, limit])`: a limit of 0 (the default) drops the trailing empty strings, a positive one caps the parts.
pub(super) fn split(re: &regex_lite::Regex, s: &str, limit: i64) -> Vec<Value> {
    let mut parts: Vec<&str> = match usize::try_from(limit) {
        Ok(n) if n > 0 => re.splitn(s, n).collect(),
        _ => re.split(s).collect(),
    };
    if limit == 0 && !s.is_empty() {
        while parts.last().is_some_and(|p| p.is_empty()) {
            parts.pop();
        }
    }
    parts
        .into_iter()
        .map(|p| Value::String(p.to_owned()))
        .collect()
}

/// Java's `String.hashCode`: `s[0]*31^(n-1) + ... + s[n-1]` over UTF-16 units, wrapping as an `int`.
fn hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// A `String` method, or `None` when it is not one.
pub(super) fn string(s: &str, name: &str, args: &[Value]) -> Option<R<Value>> {
    let a = arg_text(args, 0);
    Some(Ok(match name {
        "indexOf" => {
            let from = byte_at(s, index(args, 1).unwrap_or(0));
            let found = s.get(from..).and_then(|rest| rest.find(&a));
            Value::from(found.map_or(-1, |i| chars_to(s, from + i)))
        }
        "lastIndexOf" => {
            let upto = index(args, 1).map_or(s.len(), |n| byte_at(s, n).saturating_add(a.len()));
            let found = s.get(..upto.min(s.len())).and_then(|head| head.rfind(&a));
            Value::from(found.map_or(-1, |i| chars_to(s, i)))
        }
        "concat" => Value::String(format!("{s}{a}")),
        "compareTo" => Value::from(compare(s, &a)),
        "compareToIgnoreCase" => Value::from(compare(&s.to_lowercase(), &a.to_lowercase())),
        "contentEquals" => Value::Bool(s == a),
        "hashCode" => Value::from(hash(s)),
        "intern" => Value::String(s.to_owned()),
        "startsWith" if args.len() > 1 => {
            let from = byte_at(s, index(args, 1).unwrap_or(0));
            Value::Bool(s.get(from..).is_some_and(|rest| rest.starts_with(&a)))
        }
        "toCharArray" => Value::Array(s.chars().map(|c| Value::String(c.into())).collect()),
        "codePointAt" => Value::from(
            s.chars()
                .nth(index(args, 0).unwrap_or(0))
                .map_or(-1, |c| i64::from(u32::from(c))),
        ),
        "replaceFirst" => match regex_lite::Regex::new(&a) {
            Ok(re) => Value::String(re.replace(s, arg_text(args, 1).as_str()).into_owned()),
            Err(e) => return Some(Err(Error(format!("a pattern is not valid: {e}")))),
        },
        _ => return None,
    }))
}

/// Java's `compareTo`: the difference of the first differing characters, or of the lengths.
fn compare(a: &str, b: &str) -> i64 {
    for (x, y) in a.encode_utf16().zip(b.encode_utf16()) {
        if x != y {
            return i64::from(x) - i64::from(y);
        }
    }
    i64::try_from(a.encode_utf16().count()).unwrap_or(0)
        - i64::try_from(b.encode_utf16().count()).unwrap_or(0)
}

/// A `List` method, or `None` when it is not one.
pub(super) fn list(a: &[Value], name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        "lastIndexOf" => Value::from(
            a.iter()
                .rposition(|x| *x == arg(args, 0))
                .map_or(-1, |i| i64::try_from(i).unwrap_or(-1)),
        ),
        "containsAll" => Value::Bool(match arg(args, 0) {
            Value::Array(want) => want.iter().all(|w| a.contains(w)),
            _ => false,
        }),
        "subList" => {
            let from = index(args, 0).unwrap_or(0).min(a.len());
            let to = index(args, 1).unwrap_or(a.len()).clamp(from, a.len());
            Value::Array(a.get(from..to).unwrap_or_default().to_vec())
        }
        "toArray" => Value::Array(a.to_vec()),
        _ => return None,
    })
}

/// A `Map` method, or `None` when it is not one. A bean getter (`getKey()` of an entry) reads the property.
pub(super) fn map(o: &Map<String, Value>, name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        "containsValue" => Value::Bool(o.values().any(|v| *v == arg(args, 0))),
        "getOrDefault" => o
            .get(&arg_text(args, 0))
            .cloned()
            .unwrap_or_else(|| arg(args, 1)),
        _ if args.is_empty() => {
            let prop = name.strip_prefix("get").filter(|p| !p.is_empty())?;
            let mut c = prop.chars();
            let first = c.next()?.to_ascii_lowercase();
            o.get(&format!("{first}{}", c.as_str())).cloned()?
        }
        _ => return None,
    })
}

/// The mutating calls `methods::mutate` leaves to this file; `None` when it is not one.
pub(super) fn mutate(holder: &mut Value, name: &str, args: &[Value]) -> Option<Value> {
    Some(match (holder, name) {
        (Value::Array(a), "add") if args.len() > 1 => {
            let at = index(args, 0).unwrap_or(0).min(a.len());
            a.insert(at, arg(args, 1));
            Value::Null
        }
        (Value::Array(a), "set") => {
            let slot = a.get_mut(index(args, 0)?)?;
            std::mem::replace(slot, arg(args, 1))
        }
        (Value::Array(a), "remove") if !arg(args, 0).is_i64() && !arg(args, 0).is_u64() => {
            let want = arg(args, 0);
            let at = a.iter().position(|x| *x == want);
            Value::Bool(at.map(|i| a.remove(i)).is_some())
        }
        (Value::Array(a), "clear") => {
            a.clear();
            Value::Null
        }
        (Value::Object(o), "putIfAbsent") => {
            let k = arg_text(args, 0);
            match o.get(&k) {
                Some(v) if !v.is_null() => v.clone(),
                _ => {
                    o.insert(k, arg(args, 1));
                    Value::Null
                }
            }
        }
        (Value::Object(o), "clear") => {
            o.clear();
            Value::Null
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strings_answer_as_java_does() {
        let s = "a,b,,c,,";
        let comma = regex_lite::Regex::new(",").unwrap();
        assert_eq!(
            split(&comma, s, 0),
            vec![json!("a"), json!("b"), json!(""), json!("c")]
        );
        assert_eq!(split(&comma, s, 2), vec![json!("a"), json!("b,,c,,")]);
        assert_eq!(split(&comma, s, -1).len(), 6);
        assert_eq!(hash("hello"), 99_162_322);
        assert_eq!(compare("apple", "banana"), -1);
        assert_eq!(compare("ab", "abc"), -1);
        let call = |n: &str, a: &[Value]| string("banana", n, a).unwrap().unwrap();
        assert_eq!(call("indexOf", &[json!("an"), json!(2)]), json!(3));
        assert_eq!(call("lastIndexOf", &[json!("an")]), json!(3));
        assert_eq!(call("lastIndexOf", &[json!("an"), json!(2)]), json!(1));
        assert_eq!(
            call("replaceFirst", &[json!("a"), json!("o")]),
            json!("bonana")
        );
        assert_eq!(call("startsWith", &[json!("na"), json!(2)]), json!(true));
        assert!(string("x", "nonesuch", &[]).is_none());
    }

    #[test]
    fn lists_and_maps_answer_as_java_does() {
        let l = vec![json!(1), json!(2), json!(1)];
        assert_eq!(list(&l, "lastIndexOf", &[json!(1)]), Some(json!(2)));
        assert_eq!(
            list(&l, "subList", &[json!(1), json!(3)]),
            Some(json!([2, 1]))
        );
        assert_eq!(list(&l, "containsAll", &[json!([1, 2])]), Some(json!(true)));
        let m = json!({"key": "k", "value": 7});
        let m = m.as_object().unwrap();
        assert_eq!(map(m, "getKey", &[]), Some(json!("k")));
        assert_eq!(
            map(m, "getOrDefault", &[json!("no"), json!(0)]),
            Some(json!(0))
        );
        assert_eq!(map(m, "containsValue", &[json!(7)]), Some(json!(true)));
        let mut v = json!(["a", "b"]);
        assert_eq!(
            mutate(&mut v, "set", &[json!(1), json!("c")]),
            Some(json!("b"))
        );
        assert_eq!(mutate(&mut v, "remove", &[json!("a")]), Some(json!(true)));
        assert_eq!(v, json!(["c"]));
        let mut o = json!({"a": 1});
        assert_eq!(
            mutate(&mut o, "putIfAbsent", &[json!("a"), json!(2)]),
            Some(json!(1))
        );
        assert_eq!(
            mutate(&mut o, "putIfAbsent", &[json!("b"), json!(2)]),
            Some(Value::Null)
        );
        assert_eq!(o, json!({"a": 1, "b": 2}));
    }
}
