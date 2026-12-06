//! Anchors and aliases: what `&name` keeps and `*name` copies, each counted against the document's budget and depth.

use serde_json::Value;

use super::{MAX_DEPTH, P, R, apply_tag, blank, tag_levels};

/// An anchored value, with what a copy of it costs and how deep it nests (a scalar is 1), measured once.
pub(crate) struct Anchored {
    value: Value,
    weight: usize,
    height: usize,
}

impl P<'_> {
    pub(crate) fn anchor_name(&mut self) -> R<String> {
        let start = self.i;
        while !blank(self.peek()) && !matches!(self.peek(), Some(b',' | b'[' | b']' | b'{' | b'}'))
        {
            self.i += 1;
        }
        if self.i == start {
            return self.fail();
        }
        Ok(self.s.get(start..self.i).unwrap_or_default().to_owned())
    }

    pub(crate) fn alias(&mut self) -> R<Value> {
        let at = self.i;
        self.i += 1;
        let name = self.anchor_name()?;
        let Some((weight, height)) = self.anchors.get(&name).map(|a| (a.weight, a.height)) else {
            return Err(self.error_at(at));
        };
        // Checked before it is copied: a refused alias costs nothing. The depth limit holds for what an alias brings with
        // it too, or a chain of anchors, each holding the one before, would nest without end.
        self.count(weight)?;
        if self.depth + height > MAX_DEPTH + 1 {
            return self.fail();
        }
        Ok(self
            .anchors
            .get(&name)
            .map(|a| a.value.clone())
            .unwrap_or_default())
    }

    /// Applies a node's tag and remembers its anchor.
    pub(crate) fn finish(
        &mut self,
        v: Value,
        tag: Option<String>,
        anchor: Option<String>,
    ) -> R<Value> {
        let v = match tag {
            Some(t) => {
                self.depth -= tag_levels(&t);
                apply_tag(&t, v).ok_or_else(|| self.error_at(self.i))?
            }
            None => v,
        };
        if let Some(name) = anchor {
            let (weight, height) = measure(&v);
            self.count(weight)?;
            let value = v.clone();
            self.anchors.insert(
                name,
                Anchored {
                    value,
                    weight,
                    height,
                },
            );
        }
        Ok(v)
    }
}

/// What a copy of a value costs (its nodes and the bytes of its text, keys included) and how deep it nests. Counting nodes
/// alone let a long string be copied for the three bytes of an alias (56 KB of text grew to 256 MB).
pub(crate) fn measure(v: &Value) -> (usize, usize) {
    let fold = |(w, h): (usize, usize), (cw, ch): (usize, usize)| (w + cw, h.max(ch + 1));
    match v {
        Value::Array(a) => a.iter().map(measure).fold((1, 1), fold),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| {
                let (w, h) = measure(v);
                (k.len() + w, h)
            })
            .fold((1, 1), fold),
        Value::String(s) => (1 + s.len(), 1),
        _ => (1, 1),
    }
}
