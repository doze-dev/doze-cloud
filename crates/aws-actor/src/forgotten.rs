//! A text field that records written before carry and nothing reads any more: an endpoint learnt from the call that made a
//! record, which the server now takes from its own address instead. Records are postcard, which writes fields by place, so the
//! field keeps its place: it is read and thrown away, and written empty. No record needs a new version for it.

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// A field read and thrown away, and written empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Forgotten;

impl Serialize for Forgotten {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("")
    }
}

impl<'de> Deserialize<'de> for Forgotten {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_str(Thrown)
    }
}

struct Thrown;

impl Visitor<'_> for Thrown {
    type Value = Forgotten;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("text, which is not kept")
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Forgotten, E> {
        Ok(Forgotten)
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::Forgotten;

    #[derive(Serialize, Deserialize)]
    struct Before {
        name: String,
        endpoint: String,
        after: u64,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Now {
        name: String,
        endpoint: Forgotten,
        after: u64,
    }

    #[test]
    fn an_older_record_is_read_with_the_field_thrown_away() {
        let old = Before {
            name: "m".into(),
            endpoint: "http://127.0.0.1:52144".into(),
            after: 7,
        };
        let bytes = doze_store::record::encode("thing", 1, &old).unwrap();
        let now: Now = doze_store::record::decode("thing", 1, &bytes).unwrap();
        assert_eq!(
            now,
            Now {
                name: "m".into(),
                endpoint: Forgotten,
                after: 7
            }
        );
        let again = doze_store::record::encode("thing", 1, &now).unwrap();
        let back: Before = doze_store::record::decode("thing", 1, &again).unwrap();
        assert_eq!(
            (back.name.as_str(), back.endpoint.as_str(), back.after),
            ("m", "", 7)
        );
    }
}
