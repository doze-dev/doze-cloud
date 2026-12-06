//! The bounds: a small hostile or mistyped document is refused at once, and nothing a document says makes the reader do
//! more than its length in work or memory (plus the alias budget).
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::anchor::measure;
use super::{MAX_DEPTH, MAX_NODES, YamlError, emit, parse};

/// The input CI's fuzzer ran out of memory on (118 bytes: 45 `{`, each the key of the one before), kept as a seed.
const OOM_SEED: &[u8] = include_bytes!("../fuzz/seeds/fuzz_yaml/oom-nested-flow-map-keys");

/// The JSON a document reads to may be at most this many times its length (`{a,b}` is `{"a":null,"b":null}`).
const GROWTH: usize = 8;

/// A document of `n` repeats of something.
type Shape = fn(usize) -> String;

fn json_len(v: &Value) -> usize {
    v.to_string().len()
}

#[test]
fn the_fuzzers_out_of_memory_input_is_refused() {
    let text = std::str::from_utf8(OOM_SEED).unwrap();
    assert_eq!(text.len(), 118);
    // At the innermost `{`, the first whose end is read: a mapping is not a key.
    assert_eq!(
        parse(text).unwrap_err(),
        YamlError {
            line: 2,
            column: 47
        }
    );
}

#[test]
fn a_collection_is_not_a_key_at_any_depth() {
    // Each of these once read to JSON text of 2^n bytes (n = 20: 1 MB from 46 bytes; n = 45 never came back).
    for n in [2, 8, 12, 16, 20, 45, 99] {
        let text = format!("k:\n  {}{}\n", "{".repeat(n), "}".repeat(n));
        assert_eq!(
            parse(&text).unwrap_err(),
            YamlError {
                line: 2,
                column: n + 2
            },
            "{n}"
        );
    }
    for text in [
        "{[a, b]: c}",
        "{{a: b}: c}",
        "[[a]: b]",
        "[{a: b}: c]",
        "a: &x [1]\nb: {*x : c}\n",
        "a: &x {k: v}\nb: [*x : c]\n",
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
}

#[test]
fn scalar_keys_in_flow_still_read_as_text() {
    let v = parse("{a: 1, 2: b, true: c, 1.5: d, ~: e, 'q': f, g}\n").unwrap();
    assert_eq!(
        v,
        json!({"a": 1, "2": "b", "true": "c", "1.5": "d", "": "e", "q": "f", "g": null})
    );
    assert_eq!(
        parse("[a: 1, 2: b]\n").unwrap(),
        json!([{"a": 1}, {"2": "b"}])
    );
    assert_eq!(
        parse("a: &x name\nb: {*x : 1}\n").unwrap()["b"],
        json!({"name": 1})
    );
}

/// Documents of `n` repeats of a shape, with no aliases: what comes back is in proportion to what went in, at every size.
#[test]
fn what_is_read_grows_with_the_text_and_no_faster() {
    let shapes: [(&str, Shape); 7] = [
        ("flow map values", |n| {
            format!("{}1{}", "{a: ".repeat(n), "}".repeat(n))
        }),
        ("flow seqs", |n| {
            format!("{}{}", "[".repeat(n), "]".repeat(n))
        }),
        ("flow pairs", |n| {
            format!("{}1{}", "[a: ".repeat(n), "]".repeat(n))
        }),
        ("block maps", |n| {
            (0..n).map(|i| format!("{}a:\n", " ".repeat(i))).collect()
        }),
        ("block seqs", |n| format!("{}x\n", "- ".repeat(n))),
        ("wide flow", |n| format!("[{}]", "{a, b: [c]},".repeat(n))),
        ("wide block", |n| {
            format!("k:\n  - a: {{b: [c, d]}}\n{}", "  - e\n".repeat(n))
        }),
    ];
    for (name, shape) in shapes {
        for n in [1, 8, 12, 16, 20, 40] {
            let text = shape(n);
            let v = parse(&text).unwrap_or_else(|e| panic!("{name} {n}: {e:?}"));
            assert!(
                json_len(&v) <= GROWTH * text.len() + 16,
                "{name} {n}: {} bytes read to {}",
                text.len(),
                json_len(&v)
            );
        }
    }
}

#[test]
fn nesting_stops_at_the_depth_limit_in_every_style() {
    // The document is one level and each collection inside it one more; a scalar in the innermost is the last.
    for (open, close, ok) in [
        ("[", "]", MAX_DEPTH - 1),
        ("{a: ", "}", MAX_DEPTH - 2),
        // A pair is two levels: the sequence and the mapping in it.
        ("[a: ", "]", (MAX_DEPTH - 2) / 2),
    ] {
        let nested = |n: usize| format!("{}{}", open.repeat(n), close.repeat(n));
        assert!(parse(&nested(ok)).is_ok(), "{open} {ok}");
        assert!(parse(&nested(ok + 1)).is_err(), "{open} {}", ok + 1);
        // Unclosed, and far past the limit: refused where the limit is passed, not after reading the rest.
        let e = parse(&open.repeat(60_000)).unwrap_err();
        assert_eq!(e.line, 1);
        assert!(e.column <= open.len() * (ok + 1), "{open} {e:?}");
    }
    let block_map =
        |n: usize| -> String { (0..n).map(|i| format!("{}a:\n", " ".repeat(i))).collect() };
    let block_seq = |n: usize| format!("{}x\n", "- ".repeat(n));
    for shape in [&block_map as &dyn Fn(usize) -> String, &block_seq] {
        assert!(parse(&shape(MAX_DEPTH / 2)).is_ok());
        assert!(parse(&shape(MAX_DEPTH + 1)).is_err());
        assert!(parse(&shape(5_000)).is_err());
    }
    // Deep only through aliases: each anchor holds the one before, and the limit still holds for what is read.
    let mut text = String::from("a0: &a0 [x]\n");
    for i in 1..300 {
        text.push_str(&format!("a{i}: &a{i} [*a{}]\n", i - 1));
    }
    assert!(parse(&text).is_err());
    // Up to the limit a chain reads. An alias sits four levels in (the document, the value, its sequence, the item), and
    // the anchor before the last of `n` is `n` levels itself.
    let chain = |n: usize| -> String {
        (1..n).fold(String::from("a0: &a0 [x]\n"), |t, i| {
            t + &format!("a{i}: &a{i} [*a{}]\n", i - 1)
        })
    };
    assert!(parse(&chain(MAX_DEPTH - 3)).is_ok());
    assert!(parse(&chain(MAX_DEPTH - 2)).is_err());
}

#[test]
fn an_alias_costs_the_text_it_copies() {
    // 56 KB of text once read to 256 MB: a long string, and three bytes for each copy of it.
    for n in [4_000, 8_000, 16_000, 32_000] {
        let text = format!(
            "a: &a \"{}\"\nb: [{}]\n",
            "x".repeat(n),
            "*a,".repeat(n / 4)
        );
        let copied = n * (n / 4);
        assert_eq!(parse(&text).is_ok(), copied + n < MAX_NODES / 2, "{n}");
    }
    // Keys are text too.
    let text = format!(
        "a: &a {{{}: 1}}\nb: [{}]\n",
        "k".repeat(30_000),
        "*a,".repeat(100)
    );
    assert!(parse(&text).is_err());
    // Within the budget every copy is whole.
    let text = format!(
        "a: &a \"{}\"\nb: [{}]\n",
        "x".repeat(1_000),
        "*a,".repeat(100)
    );
    let v = parse(&text).unwrap();
    assert_eq!(v["b"].as_array().unwrap().len(), 100);
    assert!(v["b"].as_array().unwrap().iter().all(|s| s == &v["a"]));
    assert!(json_len(&v) < MAX_NODES);
}

#[test]
fn an_anchor_costs_what_it_keeps() {
    // Ninety anchors around one megabyte of text would each keep a copy of it.
    let nested = |n: usize| {
        let open: String = (0..90).map(|i| format!("&a{i} [")).collect();
        format!("{open}\"{}\"{}\n", "x".repeat(n), "]".repeat(90))
    };
    assert!(parse(&nested(1_000)).is_ok());
    assert!(parse(&nested(1_000_000)).is_err());
    // A template's worth of anchored text, used twice, is well inside it.
    let text = format!("a: &a |\n  {}\nb: *a\nc: *a\n", "x".repeat(200_000));
    assert_eq!(parse(&text).unwrap()["c"].as_str().unwrap().len(), 200_001);
}

#[test]
fn the_classic_alias_bombs_are_refused() {
    // Billion laughs: nine levels of nine aliases each.
    let mut text = String::from("a0: &a0 [lol, lol, lol, lol, lol, lol, lol, lol, lol]\n");
    for i in 1..=9 {
        let prev = format!("*a{}, ", i - 1).repeat(9);
        text.push_str(&format!("a{i}: &a{i} [{prev}]\n"));
    }
    assert!(text.len() < 1_000);
    assert!(parse(&text).is_err());
    // Doubling: each anchor is two of the one before, 2^40 strings in 600 bytes.
    let mut text = String::from("a0: &a0 x\n");
    for i in 1..=40 {
        text.push_str(&format!("a{i}: &a{i} [*a{0}, *a{0}]\n", i - 1));
    }
    assert!(parse(&text).is_err());
}

/// Shapes whose levels are not all nodes of their own in the text: a tag's wrapping, a pair in a flow sequence, a value
/// left out, a sequence at its key's indentation.
fn quiet_levels() -> [(&'static str, Shape); 9] {
    [
        ("tags on their own lines", |n| "!a\n".repeat(n)),
        ("tags in flow", |n| {
            format!("{}!GetAtt a.b{}", "!a [".repeat(n), "]".repeat(n))
        }),
        ("flow pairs", |n| {
            format!("{}{}", "[a: ".repeat(n), "]".repeat(n))
        }),
        ("flow maps without a value", |n| {
            format!("{}a{}", "{a: ".repeat(n), "}".repeat(n))
        }),
        ("flow maps with an empty value", |n| {
            format!("{}{{b: }}{}", "{a: ".repeat(n), "}".repeat(n))
        }),
        ("block maps to a null", |n| {
            (0..n).map(|i| format!("{}a:\n", " ".repeat(i))).collect()
        }),
        ("block seqs to a null", |n| format!("{}\n", "- ".repeat(n))),
        ("sequences at the key's indentation", |n| {
            (0..n).fold(String::from("a:\n"), |t, i| {
                t + &format!("{}- a:\n", " ".repeat(2 * i))
            })
        }),
        ("an alias chain", |n| {
            (1..n).fold(String::from("a0: &a0 !a [x]\n"), |t, i| {
                t + &format!("a{i}: &a{i} [k: *a{}]\n", i - 1)
            })
        }),
    ]
}

/// What is read is never deeper than the limit, so what is written from it reads again (the fuzzer's other finding: a
/// hundred tags, each on its own line, read to 101 levels that `emit` wrote and `parse` then refused).
#[test]
fn what_is_read_is_no_deeper_than_the_limit_and_reads_back() {
    let seed = include_bytes!("../fuzz/seeds/fuzz_yaml/tags-to-the-depth-limit");
    // The seed is those hundred tags and the empty text the last one stands for: a level too many, now counted.
    assert!(parse(std::str::from_utf8(seed).unwrap()).is_err());
    for (name, shape) in quiet_levels() {
        let mut read = 0;
        for n in 1..=MAX_DEPTH + 10 {
            let Ok(v) = parse(&shape(n)) else { continue };
            read += 1;
            let depth = measure(&v).1;
            assert!(depth <= MAX_DEPTH, "{name} {n}: {depth} levels");
            assert_eq!(parse(&emit(&v)), Ok(v), "{name} {n}");
        }
        assert!((20..MAX_DEPTH + 10).contains(&read), "{name}: {read} read");
    }
}
