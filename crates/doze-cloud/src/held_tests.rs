//! Every held operation of every API, generated from the models: for each resource family with an operation that stores, a round
//! trip as a client makes it (store, read, list, update, remove, read again), and every other held operation once. Each answer is
//! held to the model as strictly as a request is (required members, lengths, patterns, enums): a held answer an SDK would refuse
//! fails here. The refused list is checked too: every name in it is an operation of its API, and the gateway refuses it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_gateway::held::{self, Ask, Book, Kind, Verdict};
use aws_schema::arena::Arena;
use aws_schema::patterns::Patterns;
use aws_wire::service::Service;
use serde_json::{Map, Value};

fn services() -> Vec<Arc<dyn Service>> {
    let scratch =
        std::env::temp_dir().join(format!("doze-cloud-held-tests-{}", std::process::id()));
    let mut given = crate::config::Given::new();
    given.insert(
        "data-dir",
        (
            vec![scratch.display().to_string()],
            crate::config::Source::Flag,
        ),
    );
    let cfg = crate::config::Config::load(&given, None, &scratch).unwrap();
    let tasks = doze_runtime::Tasks::new();
    let all: Vec<&'static crate::services::Svc> = crate::services::ALL.iter().collect();
    let gw = aws_gateway::Config::new(std::net::SocketAddr::from(([127, 0, 0, 1], 0)));
    let (gateway, _, _, _) =
        crate::wire::gateway(&cfg, (gw, &aws_peers::Peers::new()), &all, &tasks, None);
    gateway.services().to_vec()
}

/// One service's held calls against one book.
struct Run<'a> {
    service: &'a dyn Service,
    patterns: Patterns,
    book: Book,
    now: i64,
    problems: &'a mut Vec<String>,
}

impl Run<'_> {
    fn name(&self, op: u32) -> &'static str {
        self.service.tables().op(op).unwrap().name
    }

    /// A client's input to `op`, from what is known of the resource; `None` (a problem noted) when it fails its own model.
    fn input(&mut self, op: u32, known: &Map<String, Value>, seed: &str) -> Option<Value> {
        let t = self.service.tables();
        let Some(shape) = t.op(op).unwrap().input else {
            return Some(Value::Object(Map::new()));
        };
        let v = held::sample(t, self.patterns, shape, known, seed);
        let mut arena = Arena::new();
        match aws_schema::json::decode(t, &self.patterns, shape, &v.to_string(), &mut arena) {
            Ok(_) => Some(v),
            Err(e) => {
                let (api, name) = (self.service.meta().sdk_id, self.name(op));
                self.problems.push(format!(
                    "{api} {name}: no valid input could be made ({e:?}): {v}"
                ));
                None
            }
        }
    }

    /// Calls `op`; an answer is checked against the output shape.
    fn call(&mut self, op: u32, input: &Value) -> Result<Value, aws_wire::ApiError> {
        self.now += 1000;
        let meta = self.service.meta();
        let ask = Ask {
            tables: self.service.tables(),
            patterns: self.patterns,
            api: meta.sdk_id,
            service: meta.signing_name,
            op,
            account: "000000000000",
            region: "us-east-1",
            input,
            now_ms: self.now,
        };
        let (out, _) = held::answer(&mut self.book, &ask)?;
        let t = self.service.tables();
        if let (Some(shape), Value::Object(_)) = (t.op(op).unwrap().output, &out) {
            let mut arena = Arena::new();
            if let Err(e) =
                aws_schema::json::decode(t, &self.patterns, shape, &out.to_string(), &mut arena)
            {
                let name = self.name(op);
                self.problems.push(format!(
                    "{} {name}: the answer fails the model ({e:?}): {out}",
                    meta.sdk_id
                ));
            }
        }
        Ok(out)
    }

    fn expect_ok(&mut self, op: u32, input: &Value) -> Option<Value> {
        match self.call(op, input) {
            Ok(v) => Some(v),
            Err(e) => {
                let name = self.name(op);
                self.problems.push(format!(
                    "{} {name}: {} {} for {input}",
                    self.service.meta().sdk_id,
                    e.code,
                    e.message
                ));
                None
            }
        }
    }
}

/// What a client knows of a resource after it was stored: what it sent, and every scalar of the answer one level down.
fn learn(known: &mut Map<String, Value>, input: &Value, out: &Value) {
    for v in [input, out] {
        let Value::Object(o) = v else { continue };
        for (k, x) in o {
            if let Value::Object(inner) = x {
                for (ik, ix) in inner {
                    known.entry(ik.clone()).or_insert_with(|| ix.clone());
                }
            }
            known.entry(k.clone()).or_insert_with(|| x.clone());
        }
    }
}

fn not_found(e: &aws_wire::ApiError) -> bool {
    ["NotFound", "DoesNotExist", "NoSuch"]
        .iter()
        .any(|w| e.code.contains(w))
}

/// The round trip of one family whose store is `store`.
fn round_trip(run: &mut Run<'_>, store: u32, others: &[(Kind, u32)]) -> bool {
    let seed = format!("held{store}");
    let Some(input) = run.input(store, &Map::new(), &seed) else {
        return false;
    };
    let Some(out) = run.expect_ok(store, &input) else {
        return false;
    };
    let mut known = Map::new();
    learn(&mut known, &input, &out);
    let order = [Kind::Read, Kind::List, Kind::Merge, Kind::Ack, Kind::Remove];
    let mut removed = false;
    for kind in order {
        for &(_, op) in others.iter().filter(|(k, _)| *k == kind) {
            let Some(input) = run.input(op, &known, &seed) else {
                continue;
            };
            if kind == Kind::Remove {
                // A remove of what is not held is the operation's not-found error: anything else must answer.
                match run.call(op, &input) {
                    Ok(_) => removed = true,
                    Err(e) if not_found(&e) => {}
                    Err(e) => {
                        run.problems
                            .push(format!("{}: {} {}", run.name(op), e.code, e.message))
                    }
                }
                continue;
            }
            match run.call(op, &input) {
                Ok(_) => {}
                // A read or change of another resource of the family (one named by a member the store did not give).
                Err(e) if not_found(&e) => {}
                Err(e) => run.problems.push(format!(
                    "{} {}: {} {}",
                    run.service.meta().sdk_id,
                    run.name(op),
                    e.code,
                    e.message
                )),
            }
        }
    }
    // Read again once removed: what was named is gone.
    if removed {
        for &(_, op) in others.iter().filter(|(k, _)| *k == Kind::Read) {
            let Some(input) = run.input(op, &known, &seed) else {
                continue;
            };
            if input.as_object().is_some_and(Map::is_empty) {
                continue;
            }
            if let Ok(v) = run.call(op, &input) {
                let (api, name) = (run.service.meta().sdk_id, run.name(op));
                run.problems
                    .push(format!("{api} {name}: still found once removed: {v}"));
            }
        }
    }
    true
}

#[test]
fn every_held_operation_answers_what_its_model_allows() {
    let mut problems = Vec::new();
    let (mut families, mut singles) = (0, 0);
    for service in services() {
        let t = service.tables();
        let api = service.meta().sdk_id;
        let mut by_family: BTreeMap<String, Vec<(Kind, u32)>> = BTreeMap::new();
        for op in (0..).take_while(|&i| t.op(i).is_some()) {
            if held::verdict(&*service, op) == Verdict::Held {
                let name = t.op(op).unwrap().name;
                by_family
                    .entry(held::family(name))
                    .or_default()
                    .push((held::kind(api, t, op, name), op));
            }
        }
        let mut run = Run {
            service: &*service,
            patterns: Patterns::new(t),
            book: Book::memory(),
            now: 1_765_000_000_000,
            problems: &mut problems,
        };
        for ops in by_family.values() {
            let stores: Vec<u32> = ops
                .iter()
                .filter(|(k, _)| *k == Kind::Store)
                .map(|(_, o)| *o)
                .collect();
            let others: Vec<(Kind, u32)> = ops
                .iter()
                .filter(|(k, _)| *k != Kind::Store)
                .copied()
                .collect();
            if let Some(&store) = stores.first() {
                families += usize::from(round_trip(&mut run, store, &others));
                for &more in stores.iter().skip(1) {
                    let _ = round_trip(&mut run, more, &[]);
                }
            } else {
                for &(_, op) in &others {
                    singles += 1;
                    let Some(input) = run.input(op, &Map::new(), "single") else {
                        continue;
                    };
                    match run.call(op, &input) {
                        Ok(_) => {}
                        Err(e) if not_found(&e) || e.code == "ResourceNotFoundException" => {}
                        Err(e) => run.problems.push(format!(
                            "{api} {}: {} {}",
                            run.name(op),
                            e.code,
                            e.message
                        )),
                    }
                }
            }
        }
    }
    eprintln!(
        "held: {families} families round-tripped, {singles} operations of families with no store called once"
    );
    assert!(families > 50, "too few families: {families}");
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn every_refused_name_is_an_operation_and_is_refused() {
    let notes = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/aws/compatibility-notes.toml"
    ))
    .unwrap();
    let services = services();
    let mut api = String::new();
    let mut checked = 0;
    for line in notes.lines() {
        if let Some(name) = line
            .strip_prefix("[api.\"")
            .and_then(|s| s.strip_suffix("\"]"))
        {
            name.clone_into(&mut api);
        }
        let Some(list) = line.strip_prefix("refuse = ") else {
            continue;
        };
        let service = services
            .iter()
            .find(|s| s.meta().sdk_id == api)
            .unwrap_or_else(|| panic!("no API {api}"));
        for op in list.split('"').skip(1).step_by(2) {
            let ix = service
                .tables()
                .find_op(op)
                .unwrap_or_else(|| panic!("{api} has no operation {op}"));
            let verdict = held::verdict(&**service, ix);
            assert!(
                matches!(verdict, Verdict::Refused | Verdict::Built),
                "{api} {op}: {verdict:?}"
            );
            checked += 1;
        }
    }
    // A floor that shows the notes were read; it falls as refused operations are built.
    assert!(checked >= 25, "{checked}");
}
