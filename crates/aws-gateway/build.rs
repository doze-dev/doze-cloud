//! Reads the held-operation keys of `docs/aws/compatibility-notes.toml` into a Rust table the gateway embeds (`held/notes.rs`):
//! the operations that stay refused by name (`refuse`), and the overrides for names that break the verb pattern (`held_as`) or the
//! resource key (`held_key`), and the error a read of a missing resource gives where the model names none (`held_missing`). Only these keys are read; the rest of the file is the compatibility page's. The format is checked
//! here, so a key the gateway cannot read fails the build instead of being ignored.

use std::fmt::Write as _;
use std::path::PathBuf;

type Fail = Box<dyn std::error::Error>;

/// One section's held keys.
#[derive(Default)]
struct Api {
    name: String,
    refuse: Vec<String>,
    held_as: Vec<(String, String)>,
    held_key: Vec<(String, String)>,
    held_missing: Vec<(String, String)>,
}

fn main() -> Result<(), Fail> {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let notes = dir.join("../../docs/aws/compatibility-notes.toml");
    println!("cargo:rerun-if-changed={}", notes.display());
    let text = std::fs::read_to_string(&notes)?;
    let apis = parse(&text)?;
    let out = PathBuf::from(std::env::var("OUT_DIR")?).join("held_notes.rs");
    std::fs::write(out, emit(&apis)?)?;
    Ok(())
}

/// The sections with a held key, in file order.
fn parse(text: &str) -> Result<Vec<Api>, Fail> {
    let mut apis: Vec<Api> = Vec::new();
    let mut current: Option<Api> = None;
    let mut pending = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if pending.is_empty() && trimmed.starts_with('[') && !trimmed.contains('=') {
            apis.extend(current.take());
            current = trimmed
                .strip_prefix("[api.\"")
                .and_then(|s| s.strip_suffix("\"]"))
                .map(|name| Api {
                    name: name.to_owned(),
                    ..Api::default()
                });
            continue;
        }
        if trimmed.starts_with('#') || trimmed.is_empty() && pending.is_empty() {
            continue;
        }
        pending.push_str(trimmed);
        pending.push(' ');
        if !balanced(&pending) {
            continue;
        }
        let entry = std::mem::take(&mut pending);
        if let Some(api) = current.as_mut() {
            read_key(api, &entry)?;
        }
    }
    apis.extend(current);
    Ok(apis
        .into_iter()
        .filter(|a| {
            !(a.refuse.is_empty()
                && a.held_as.is_empty()
                && a.held_key.is_empty()
                && a.held_missing.is_empty())
        })
        .collect())
}

/// Whether every bracket and brace opened outside a string is closed.
fn balanced(s: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0_i32, false, false);
    for c in s.chars() {
        match (quoted, escaped, c) {
            (true, true, _) => escaped = false,
            (true, false, '\\') => escaped = true,
            (_, _, '"') => quoted = !quoted,
            (false, _, '[' | '{') => depth += 1,
            (false, _, ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth <= 0 && !quoted
}

fn read_key(api: &mut Api, entry: &str) -> Result<(), Fail> {
    let Some((key, value)) = entry.split_once('=') else {
        return Ok(());
    };
    match key.trim() {
        "refuse" => api.refuse = strings(value),
        "held_as" => api.held_as = pairs(value)?,
        "held_key" => api.held_key = pairs(value)?,
        "held_missing" => api.held_missing = pairs(value)?,
        _ => {}
    }
    for (op, error) in &api.held_missing {
        let ok = error
            .split_once(' ')
            .is_some_and(|(status, code)| status.parse::<u16>().is_ok() && !code.is_empty());
        if !ok {
            return Err(format!("{op}: held_missing is \"<status> <code>\", not {error:?}").into());
        }
    }
    for (op, kind) in &api.held_as {
        if !["store", "read", "list", "merge", "remove", "ack"].contains(&kind.as_str()) {
            return Err(format!("{}: held_as {op} = {kind:?} is not a kind", api.name).into());
        }
    }
    Ok(())
}

/// Every quoted string in `s`, in order.
fn strings(s: &str) -> Vec<String> {
    s.split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, part)| part.to_owned())
        .collect()
}

/// An inline table of string values: `{ Op = "value", "Op2" = "value" }`.
fn pairs(s: &str) -> Result<Vec<(String, String)>, Fail> {
    let body = s
        .trim()
        .strip_prefix('{')
        .and_then(|b| b.strip_suffix('}'))
        .ok_or_else(|| format!("not an inline table: {s}"))?;
    body.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p
                .split_once('=')
                .ok_or_else(|| format!("not a key = value: {p}"))?;
            let (k, v) = (k.trim().trim_matches('"'), v.trim());
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .ok_or_else(|| format!("{k}: the value must be a string"))?;
            Ok((k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn emit(apis: &[Api]) -> Result<String, Fail> {
    let mut refuse: Vec<(&str, &str)> = Vec::new();
    let mut held_as: Vec<(&str, &str, &str)> = Vec::new();
    let mut held_key: Vec<(&str, &str, &str)> = Vec::new();
    let mut held_missing: Vec<(&str, &str, &str)> = Vec::new();
    for api in apis {
        held_missing.extend(
            api.held_missing
                .iter()
                .map(|(op, v)| (api.name.as_str(), op.as_str(), v.as_str())),
        );
        refuse.extend(api.refuse.iter().map(|op| (api.name.as_str(), op.as_str())));
        held_as.extend(
            api.held_as
                .iter()
                .map(|(op, v)| (api.name.as_str(), op.as_str(), v.as_str())),
        );
        held_key.extend(
            api.held_key
                .iter()
                .map(|(op, v)| (api.name.as_str(), op.as_str(), v.as_str())),
        );
    }
    refuse.sort_unstable();
    held_as.sort_unstable();
    held_key.sort_unstable();
    let mut out =
        String::from("// Generated by build.rs from docs/aws/compatibility-notes.toml.\n");
    writeln!(
        out,
        "pub(super) static REFUSE: &[(&str, &str)] = &{refuse:?};"
    )?;
    writeln!(
        out,
        "pub(super) static HELD_AS: &[(&str, &str, &str)] = &{held_as:?};"
    )?;
    writeln!(
        out,
        "pub(super) static HELD_KEY: &[(&str, &str, &str)] = &{held_key:?};"
    )?;
    writeln!(
        out,
        "pub(super) static HELD_MISSING: &[(&str, &str, &str)] = &{held_missing:?};"
    )?;
    Ok(out)
}
