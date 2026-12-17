//! What Fargate asks of a task definition: the `awsvpc` network mode, and a cpu and memory at the task level that are one of
//! the sizes it sells.

use aws_wire::ApiError;
use serde_json::{Map, Value};

use crate::errors::client;

/// Whether the definition asks for Fargate.
pub(crate) fn asked(body: &Map<String, Value>) -> bool {
    body.get("requiresCompatibilities")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|c| c.as_str() == Some("FARGATE")))
}

/// Refuses a definition that asks for Fargate and could not run there.
///
/// # Errors
/// `ClientException` with what Fargate wants instead.
pub(crate) fn check(body: &Map<String, Value>, mode: &str) -> Result<(), ApiError> {
    if !asked(body) {
        return Ok(());
    }
    if mode != "awsvpc" {
        return Err(client(
            "Fargate only supports network mode \u{2018}awsvpc\u{2019}.",
        ));
    }
    let cpu = given(body, "cpu")?;
    let memory = given(body, "memory")?;
    if let (Some(c), Some(m)) = (cpu_units(cpu), memory_mib(memory))
        && !size_exists(c, m)
    {
        return Err(client(format!(
            "No Fargate configuration exists for given values: {c} CPU, {m} memory. See the Amazon ECS documentation for the valid values."
        )));
    }
    Ok(())
}

fn given<'a>(body: &'a Map<String, Value>, member: &str) -> Result<&'a str, ApiError> {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            client(format!(
                "Fargate requires that '{member}' be defined at the task level."
            ))
        })
}

/// A task's `cpu` in CPU units: written as units (`256`) or as vCPUs (`.25 vCPU`).
fn cpu_units(text: &str) -> Option<i64> {
    let text = text.trim().to_ascii_lowercase();
    match text.strip_suffix("vcpu") {
        Some(n) => thousandths(n.trim()).map(|t| t * 1024 / 1000),
        None => text.parse().ok(),
    }
}

/// A task's `memory` in MiB: written as MiB (`512`) or as GB (`0.5 GB`).
pub(crate) fn memory_mib(text: &str) -> Option<i64> {
    let text = text.trim().to_ascii_lowercase();
    match text.strip_suffix("gb") {
        Some(n) => thousandths(n.trim()).map(|t| t * 1024 / 1000),
        None => text.parse().ok(),
    }
}

/// A decimal with up to three places, in thousandths (`0.25` is 250).
fn thousandths(text: &str) -> Option<i64> {
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    if (whole.is_empty() && part.is_empty()) || part.len() > 3 {
        return None;
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let part: i64 = format!("{part:0<3}").parse().ok()?;
    whole.checked_mul(1000)?.checked_add(part)
}

/// Whether Fargate sells a task of `cpu` units with `memory` MiB. Sizes above 16 vCPU are not judged here.
fn size_exists(cpu: i64, memory: i64) -> bool {
    let steps = |from: i64, to: i64, by: i64| (from..=to).contains(&memory) && memory % by == 0;
    match cpu {
        256 => [512, 1024, 2048].contains(&memory),
        512 => steps(1024, 4096, 1024),
        1024 => steps(2048, 8192, 1024),
        2048 => steps(4096, 16_384, 1024),
        4096 => steps(8192, 30_720, 1024),
        8192 => steps(16_384, 61_440, 4096),
        16_384 => steps(32_768, 122_880, 8192),
        other => other > 16_384,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(v: &Value) -> String {
        let body = v.as_object().cloned().unwrap_or_default();
        let mode = body
            .get("networkMode")
            .and_then(Value::as_str)
            .unwrap_or("bridge");
        check(&body, mode).map_or_else(|e| e.message, |()| "ok".to_owned())
    }

    #[test]
    fn a_fargate_definition_needs_awsvpc_and_a_size_that_is_sold() {
        let sized = |cpu: &str, memory: &str| {
            said(
                &json!({"requiresCompatibilities": ["FARGATE"], "networkMode": "awsvpc", "cpu": cpu, "memory": memory}),
            )
        };
        for (cpu, memory) in [
            ("256", "512"),
            (".25 vCPU", "0.5GB"),
            ("1 vcpu", "2 GB"),
            ("512", "4096"),
            ("8192", "20480"),
            ("16384", "122880"),
        ] {
            assert_eq!(sized(cpu, memory), "ok", "{cpu} {memory}");
        }
        assert_eq!(
            sized("256", "8192"),
            "No Fargate configuration exists for given values: 256 CPU, 8192 memory. See the Amazon ECS documentation for the valid values."
        );
        assert!(sized("300", "512").starts_with("No Fargate configuration"));
        assert!(sized("8192", "17408").starts_with("No Fargate configuration"));
        assert_eq!(
            said(&json!({"requiresCompatibilities": ["FARGATE"], "cpu": "256", "memory": "512"})),
            "Fargate only supports network mode ‘awsvpc’."
        );
        assert_eq!(
            said(&json!({"requiresCompatibilities": ["FARGATE"], "networkMode": "awsvpc"})),
            "Fargate requires that 'cpu' be defined at the task level."
        );
        assert_eq!(said(&json!({"requiresCompatibilities": ["EC2"]})), "ok");
    }
}
