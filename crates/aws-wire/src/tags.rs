//! Tags as an API writes them: a list of `{"Key": k, "Value": v}` objects, or `{"key": k, "value": v}` in the APIs that write
//! their members in lower case (Step Functions, ECS).

use serde_json::{Value, json};

/// A tag: a key and a value, as a pair or a borrowed pair (a map's entry, a list's item).
pub trait Tag {
    fn key(&self) -> &str;
    fn value(&self) -> &str;
}

impl<K: AsRef<str>, V: AsRef<str>> Tag for (K, V) {
    fn key(&self) -> &str {
        self.0.as_ref()
    }
    fn value(&self) -> &str {
        self.1.as_ref()
    }
}

impl<T: Tag> Tag for &T {
    fn key(&self) -> &str {
        (*self).key()
    }
    fn value(&self) -> &str {
        (*self).value()
    }
}

/// One tag as `{"Key": k, "Value": v}`.
pub fn entry(tag: impl Tag) -> Value {
    json!({"Key": tag.key(), "Value": tag.value()})
}

/// One tag as `{"key": k, "value": v}`.
pub fn entry_lower_case(tag: impl Tag) -> Value {
    json!({"key": tag.key(), "value": tag.value()})
}

/// `tags` as `[{"Key": k, "Value": v}]`, in the order given.
pub fn list(tags: impl IntoIterator<Item = impl Tag>) -> Value {
    Value::Array(tags.into_iter().map(entry).collect())
}

/// `tags` as `[{"key": k, "value": v}]`, in the order given.
pub fn list_lower_case(tags: impl IntoIterator<Item = impl Tag>) -> Value {
    Value::Array(tags.into_iter().map(entry_lower_case).collect())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn tags_are_listed_in_either_case() {
        let tags = BTreeMap::from([
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "2".to_owned()),
        ]);
        assert_eq!(
            list(&tags),
            json!([{"Key": "a", "Value": "1"}, {"Key": "b", "Value": "2"}])
        );
        assert_eq!(
            list_lower_case(&tags),
            json!([{"key": "a", "value": "1"}, {"key": "b", "value": "2"}])
        );
        assert_eq!(entry(("k", "v")), json!({"Key": "k", "Value": "v"}));
    }
}
