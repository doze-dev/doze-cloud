//! `doze-cloud aws data` as a person reads it: where the space goes, the biggest first, and what to type to get it back. Pure functions
//! over the report's JSON (the same document `GET /_doze/data` answers), so the server and the local engine print alike.

use serde_json::Value;

use crate::style::Style;

/// Bytes as a person reads them: `812 B`, `4.0 KB`, `86 MB`, `4.2 GB`.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[allow(clippy::cast_precision_loss)]
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1024.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    let u = UNITS.get(unit).copied().unwrap_or("TB");
    if v < 10.0 {
        format!("{v:.1} {u}")
    } else {
        format!("{v:.0} {u}")
    }
}

/// A count with thousands separators: `212,418`.
pub(crate) fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A count and its unit, singular for one: `1 message`, `212,418 messages`.
pub(crate) fn count_of(n: u64, units: &str) -> String {
    let unit = if n == 1 {
        units.strip_suffix('s').unwrap_or(units)
    } else {
        units
    };
    format!("{} {unit}", count(n))
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn reclaimable(service: &Value) -> u64 {
    list(service, "files")
        .iter()
        .map(|f| u(f, "reclaimable"))
        // A new file keeps about a megabyte in reserve; only what a compaction is worth running for is said.
        .filter(|r| *r >= doze_store_worth())
        .sum()
}

fn by_size(items: &[Value]) -> Vec<&Value> {
    let mut sorted: Vec<&Value> = items.iter().collect();
    sorted.sort_by(|a, b| {
        u(b, "bytes")
            .cmp(&u(a, "bytes"))
            .then_with(|| s(a, "name").cmp(s(b, "name")))
    });
    sorted
}

/// What a service holds, by what it is: `3 queues`, `1 function, 2 layers`, `0 topics`. What belongs to no resource (Lambda's
/// unused code) is not counted.
fn things(service: &Value) -> String {
    let (own_one, own_many) = (s(service, "one"), s(service, "many"));
    if own_many.is_empty() {
        return String::new();
    }
    let mut counts: Vec<(&str, &str, u64)> = vec![(own_one, own_many, 0)];
    for r in list(service, "resources") {
        let kind = r.get("kind").filter(|k| !k.is_null());
        let (one, many) = kind.map_or((own_one, own_many), |k| (s(k, "one"), s(k, "many")));
        if many.is_empty() {
            continue;
        }
        match counts.iter_mut().find(|c| c.1 == many) {
            Some(c) => c.2 += 1,
            None => counts.push((one, many, 1)),
        }
    }
    if counts.iter().any(|c| c.2 > 0) {
        counts.retain(|c| c.2 > 0);
    }
    let said: Vec<String> = counts
        .iter()
        .map(|(one, many, n)| format!("{} {}", count(*n), if *n == 1 { one } else { many }))
        .collect();
    said.join(", ")
}

/// What a reset removes, a line for each service: what `report` says it holds, not only how much data is in it (a queue with no
/// message goes too). `looked` is the reset's own dry run, which also counts what no service has: the requests of operations
/// that are only stored.
pub(crate) fn going(looked: &[Value], report: &[Value]) -> String {
    let lines: Vec<(&str, String)> = looked
        .iter()
        .filter_map(|l| {
            let (name, items) = (s(l, "service"), u(l, "items"));
            if name == "held" {
                let what = format!(
                    "{} that doze-cloud only stores",
                    count_of(items, "settings")
                );
                return Some(("Other", what));
            }
            let service = report.iter().find(|r| s(r, "name") == name)?;
            let holds = things(service);
            let data = match s(service, "units") {
                units if items > 0 && empties(service) => format!(" ({})", count_of(items, units)),
                _ => String::new(),
            };
            Some((s(service, "title"), format!("{holds}{data}")))
        })
        .collect();
    let width = lines.iter().map(|l| l.0.len()).max().unwrap_or(0);
    lines
        .iter()
        .map(|(title, what)| format!("  {}  {what}\n", crate::style::pad(title, width)))
        .collect()
}

/// What one resource is called: its own word, or the service's; `data` for what belongs to no resource.
fn word<'a>(service: &'a Value, r: &'a Value) -> &'a str {
    match r.get("kind").filter(|k| !k.is_null()) {
        None => s(service, "one"),
        Some(k) => k.get("one").and_then(Value::as_str).unwrap_or("data"),
    }
}

/// Whether `data empty` takes a resource of this service whole. A report of an older server does not say: it did.
fn empties(service: &Value) -> bool {
    service
        .get("empties")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The overview: every service with data, the largest first, then what is worth a look.
pub(crate) fn overview(report: &Value, shown_dir: &str, st: Style) -> String {
    let services = by_size(list(report, "services"));
    let total = u(report, "bytes");
    if services.is_empty() || total == 0 {
        return format!("doze-cloud keeps nothing yet in {shown_dir}.\n");
    }
    let free: u64 = services.iter().map(|svc| reclaimable(svc)).sum();
    let mut out = format!(
        "doze-cloud keeps {} in {shown_dir}\n",
        st.bold(&size(total))
    );
    if free > 0 {
        out.push_str(&format!(
            "  {} of it is free space inside doze-cloud's files: {} gives it back\n",
            size(free),
            st.cyan("doze-cloud aws data compact")
        ));
    }
    out.push('\n');
    let width = services
        .iter()
        .map(|x| s(x, "title").len())
        .max()
        .unwrap_or(0);
    let held: Vec<String> = services.iter().map(|svc| things(svc)).collect();
    let held_width = held.iter().map(String::len).max().unwrap_or(0);
    for (svc, held) in services.iter().zip(&held) {
        let resources = by_size(list(svc, "resources"));
        let mut line = format!(
            "  {}  {:>7}   {}  ",
            crate::style::pad(s(svc, "title"), width),
            size(u(svc, "bytes")),
            crate::style::pad(held, held_width)
        );
        if let Some(top) = resources.first().filter(|r| u(r, "bytes") > 0) {
            line.push_str(&st.dim(&format!(
                "largest: {} {}",
                s(top, "name"),
                size(u(top, "bytes"))
            )));
        }
        if let Some(e) = svc.get("error").and_then(Value::as_str) {
            line.push_str(&st.red(&format!("could not ask: {e}")));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str(&worth_a_look(&services, st));
    out.push_str(&st.dim("\nOne service: doze-cloud aws data <service>   Remove: doze-cloud aws data empty <service> <name>   Start over: doze-cloud aws data reset\n"));
    out
}

/// The notes of every resource, largest first: data a person may not know is there, and what removes it.
fn worth_a_look(services: &[&Value], st: Style) -> String {
    let mut notes: Vec<(u64, String)> = Vec::new();
    for svc in services {
        for r in list(svc, "resources") {
            for n in list(r, "notes") {
                let mut line = format!(
                    "  {} {} ({}): {}",
                    st.yellow("!"),
                    s(r, "name"),
                    s(svc, "title"),
                    s(n, "text")
                );
                if let Some(cmd) = suggestion(s(svc, "name"), r, n.get("prune")) {
                    line.push_str(&format!("\n      {}", st.cyan(&cmd)));
                }
                notes.push((u(n, "bytes"), line));
            }
        }
    }
    if notes.is_empty() {
        return String::new();
    }
    notes.sort_by_key(|n| std::cmp::Reverse(n.0));
    let mut out = String::from("\nWorth a look\n");
    for (_, line) in notes.iter().take(8) {
        out.push_str(line);
        out.push('\n');
    }
    if notes.len() > 8 {
        out.push_str(&st.dim(&format!(
            "  and {} more: doze-cloud aws data <service>\n",
            notes.len() - 8
        )));
    }
    out
}

/// The command a note's prune is, when it has one.
pub(crate) fn suggestion(service: &str, resource: &Value, prune: Option<&Value>) -> Option<String> {
    let p = prune.filter(|p| !p.is_null())?;
    let mut cmd = format!("doze-cloud aws data empty {service}");
    let name = s(resource, "name");
    // A name in parentheses is a service-wide group (Lambda's unused code), not a resource to name.
    if p.get("unused").and_then(Value::as_bool) == Some(true) && name.starts_with('(') {
        return Some(format!("{cmd} --unused"));
    }
    if p.get("unused").and_then(Value::as_bool) == Some(true) {
        return Some(format!("{cmd} {} --unused", quoted(name)));
    }
    cmd.push(' ');
    cmd.push_str(&quoted(s(resource, "name")));
    if let Some(prefix) = p.get("prefix").and_then(Value::as_str) {
        cmd.push_str(&format!(" --prefix {}", quoted(prefix)));
    }
    if p.get("old_versions").and_then(Value::as_bool) == Some(true) {
        cmd.push_str(" --old-versions");
    }
    if let Some(before) = p.get("before_ms").and_then(Value::as_i64) {
        cmd.push_str(&format!(
            " --older-than {}",
            age(aws_core::time::now_ms() - before)
        ));
    }
    Some(cmd)
}

fn quoted(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:".contains(c))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// An age as `--older-than` reads it, rounded down to the largest whole unit.
fn age(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    match secs {
        s if s >= 86_400 => format!("{}d", s / 86_400),
        s if s >= 3_600 => format!("{}h", s / 3_600),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// One service: its resources, the largest first.
pub(crate) fn service(svc: &Value, st: Style) -> String {
    let resources = by_size(list(svc, "resources"));
    let mut out = format!(
        "{} keeps {} on disk",
        st.bold(s(svc, "title")),
        size(u(svc, "bytes"))
    );
    let free = reclaimable(svc);
    if free > 0 {
        out.push_str(&format!(
            " ({} of it reclaimable: doze-cloud aws data compact)",
            size(free)
        ));
    }
    out.push('\n');
    if let Some(e) = svc.get("error").and_then(Value::as_str) {
        out.push_str(&st.red(&format!("  It could not say what it holds: {e}\n")));
    }
    if resources.is_empty() {
        if s(svc, "many").is_empty() {
            out.push_str(
                "  Settings and definitions only: `doze-cloud aws data reset <service>` removes them.\n",
            );
        } else {
            out.push_str(&format!("  No {}.\n", s(svc, "many")));
        }
        return out;
    }
    let width = resources
        .iter()
        .map(|r| s(r, "name").len())
        .max()
        .unwrap_or(0)
        .min(60);
    let regions: std::collections::BTreeSet<&str> =
        resources.iter().map(|r| s(r, "region")).collect();
    out.push('\n');
    for r in &resources {
        let region = if regions.len() > 1 {
            format!("  {}", s(r, "region"))
        } else {
            String::new()
        };
        let marks = if list(r, "notes").is_empty() {
            String::new()
        } else {
            format!("  {}", st.yellow("!"))
        };
        out.push_str(&format!(
            "  {}  {:>7}  {}{region}{marks}\n",
            crate::style::pad(s(r, "name"), width),
            size(u(r, "bytes")),
            count_of(u(r, "items"), s(svc, "units")),
        ));
    }
    let name = s(svc, "name");
    let mut hint = format!("\nOne {}: doze-cloud aws data {name} <name>", s(svc, "one"));
    if empties(svc) {
        hint.push_str(&format!(
            "   Empty one: doze-cloud aws data empty {name} <name>"
        ));
    }
    hint.push('\n');
    out.push_str(&st.dim(&hint));
    out
}

/// One resource: its size, and each note with what removes it.
pub(crate) fn resource(svc: &Value, r: &Value, st: Style) -> String {
    let service = s(svc, "name");
    let mut out = format!(
        "{} {} {}  ({})\n  {} in {}\n",
        s(svc, "title"),
        word(svc, r),
        st.bold(s(r, "name")),
        s(r, "region"),
        size(u(r, "bytes")),
        count_of(u(r, "items"), s(svc, "units")),
    );
    for n in list(r, "notes") {
        out.push_str(&format!("  {} {}", st.yellow("!"), s(n, "text")));
        if u(n, "bytes") > 0 {
            out.push_str(&format!(" ({})", size(u(n, "bytes"))));
        }
        out.push('\n');
        if let Some(cmd) = suggestion(service, r, n.get("prune")) {
            out.push_str(&format!("      {}\n", st.cyan(&cmd)));
        }
    }
    let command = format!(
        "doze-cloud aws data empty {service} {}",
        quoted(s(r, "name"))
    );
    if empties(svc) {
        // Emptying takes the service's own resources and the leftovers; anything else goes by its note, if at all.
        let how = match r.get("kind").filter(|k| !k.is_null()) {
            None => Some(format!("Empty it (the {} stays):", s(svc, "one"))),
            Some(k) if s(k, "one").is_empty() => Some("Empty it:".to_owned()),
            Some(_) => None,
        };
        if let Some(how) = how {
            out.push_str(&format!("\n  {how}  {}\n", st.cyan(&command)));
        }
    }
    let prunes: Vec<&str> = list(svc, "prunes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !prunes.is_empty() {
        let flags: Vec<String> = prunes
            .iter()
            .map(|p| match *p {
                "before" => "--older-than <age>".to_owned(),
                "prefix" => "--prefix <p>".to_owned(),
                other => format!("--{other}"),
            })
            .collect();
        out.push_str(&if empties(svc) {
            st.dim(&format!(
                "  Only part of it:          {}\n",
                flags.join(", ")
            ))
        } else {
            format!(
                "\n  What can go:  {}\n",
                st.cyan(&format!("{command} {}", flags.join(" or ")))
            )
        });
    }
    out
}

#[cfg(test)]
#[path = "data_show_tests.rs"]
mod tests;

/// The least free space in one file worth a compaction (doze-store's own threshold for compacting on close).
const fn doze_store_worth() -> u64 {
    4 << 20
}
