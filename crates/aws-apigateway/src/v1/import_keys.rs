//! `ImportApiKeys`: API keys from a CSV file, in AWS's documented format (developer guide, "API Gateway API key file format"): a
//! header row naming `Name` and `Key` (case ignored, any order), optionally `Description`, `Enabled` and `UsagePlanIds` (a quoted,
//! comma-separated list); other columns are ignored. A key is 20 to 128 characters, a name at most 1024. Missing values are an empty
//! string, and `Enabled` is `true`. A key whose value is already there is overwritten (two keys are the same key when their values
//! are). A row that cannot be imported is a warning; with `failonwarnings` nothing is imported. The short-key warning and the refusal
//! are recorded (2026-11-19); the other warning texts are `(memory)`.

use serde_json::{Map, Value, json};

use crate::core::Core;
use crate::doc::{Doc, put, text};
use crate::errors::bad;
use crate::req::{Req, Res, new_id};

/// The fields of one CSV line: commas separate, a field in double or single quotes may hold commas, and a doubled quote inside is one.
fn fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                if chars.peek() == Some(&q) {
                    cur.push(q);
                    chars.next();
                } else {
                    quote = None;
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') if cur.trim().is_empty() => {
                cur.clear();
                quote = Some(c);
            }
            (None, ',') => out.push(std::mem::take(&mut cur).trim().to_owned()),
            (None, c) => cur.push(c),
        }
    }
    out.push(cur.trim().to_owned());
    out
}

/// One row read, by lower-cased column name.
struct Row {
    name: String,
    key: String,
    description: String,
    enabled: bool,
    plans: Vec<String>,
}

fn row(header: &[String], line: &str) -> Row {
    let cells = fields(line);
    let get = |col: &str| {
        header
            .iter()
            .position(|h| h == col)
            .and_then(|i| cells.get(i))
            .cloned()
            .unwrap_or_default()
    };
    let enabled = get("enabled");
    Row {
        name: get("name"),
        key: get("key"),
        description: get("description"),
        enabled: !enabled.eq_ignore_ascii_case("false"),
        plans: get("usageplanids")
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
    }
}

/// Why a row cannot be imported, if it cannot; `n` counts the records from 1. Recorded 2026-11-19: `Skipped invalid record: 1. API
/// Key value should be at least 20 characters`; the other reasons are written the same way `(memory)`.
fn problem(core: &Core, n: usize, r: &Row) -> Option<String> {
    let why = |reason: String| Some(format!("Skipped invalid record: {n}. {reason}"));
    let length = r.key.chars().count();
    if length < 20 {
        return why("API Key value should be at least 20 characters".into());
    }
    if length > 128 {
        return why("API Key value should be at most 128 characters".into());
    }
    if r.name.chars().count() > 1024 {
        return why("API Key name should be at most 1024 characters".into());
    }
    r.plans
        .iter()
        .find(|p| core.plans.get(p).is_none())
        .and_then(|p| why(format!("Invalid usage plan id specified: {p}")))
}

fn store(core: &mut Core, r: &Row, now: f64) -> Result<String, aws_seal::random::NoRandomness> {
    let existing = core
        .keys
        .iter()
        .find(|(_, k)| text(&k.0, "value") == Some(r.key.as_str()))
        .map(|(id, k)| (id.to_owned(), k.0.clone()));
    let (id, mut k) = match existing {
        Some(found) => found,
        None => {
            let id = new_id(10)?;
            let k = json!({"id": id, "value": r.key, "createdDate": now, "stageKeys": []});
            (id, k)
        }
    };
    put(&mut k, "name", json!(r.name));
    put(&mut k, "description", json!(r.description));
    put(&mut k, "enabled", json!(r.enabled));
    put(&mut k, "lastUpdatedDate", json!(now));
    core.keys.insert(id.clone(), Doc(k));
    for p in &r.plans {
        if let Some(Doc(plan)) = core.plans.get_mut(p)
            && let Some(Value::Array(keys)) = plan
                .as_object_mut()
                .map(|o| o.entry("_keys").or_insert_with(|| json!([])))
            && !keys.iter().any(|k| k.as_str() == Some(id.as_str()))
        {
            keys.push(json!(id));
        }
    }
    Ok(id)
}

/// `ImportApiKeys`.
pub(super) fn import(core: &mut Core, r: &Req) -> Res {
    let raw = aws_core::base64::decode(r.s("body")).unwrap_or_default();
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty());
    let header: Vec<String> = lines
        .next()
        .map(fields)
        .unwrap_or_default()
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();
    if !header.iter().any(|h| h == "key") || !header.iter().any(|h| h == "name") {
        return Err(bad(
            "Invalid API key file: the header row must name the Name and Key columns",
        ));
    }
    let rows: Vec<Row> = lines.map(|l| row(&header, l)).collect();
    let warnings: Vec<String> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, x)| problem(core, i + 1, x))
        .collect();
    if r.flag("failOnWarnings") == Some(true) && !warnings.is_empty() {
        // Recorded 2026-11-19.
        return Err(bad(format!(
            "Warnings found during import:\n\t{}",
            warnings.join("\n\t")
        )));
    }
    let now = r.now_secs();
    let ids: Vec<Value> = rows
        .iter()
        .enumerate()
        .filter(|(i, x)| problem(core, i + 1, x).is_none())
        .map(|(_, x)| x)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|x| store(core, x, now).map(|id| json!(id)))
        .collect::<Result<_, _>>()?;
    // Recorded 2026-11-19: `warnings` is there when empty too.
    let mut out = Map::new();
    out.insert("ids".into(), Value::Array(ids));
    out.insert("warnings".into(), json!(warnings));
    Ok(json!(out).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_fields_keep_their_commas() {
        assert_eq!(
            fields("true,My Key,apikey1234abcdefghij0123456789,\"c7y23b,glvrsr\""),
            vec![
                "true",
                "My Key",
                "apikey1234abcdefghij0123456789",
                "c7y23b,glvrsr"
            ]
        );
        assert_eq!(
            fields("'a,b', \"say \"\"hi\"\"\""),
            vec!["a,b", "say \"hi\""]
        );
    }
}
