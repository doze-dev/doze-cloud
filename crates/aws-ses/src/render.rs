//! The Handlebars SES renders templates with, the part of it SES documents: `{{name}}` and nested `{{a.b}}`, `{{this}}` and
//! `../`, `{{#if}}`, `{{#unless}}`, `{{#each}}` (with `@index`, `@key`, `@first`, `@last`) and `{{#with}}`, each with `{{else}}`,
//! comments, and inline partials (`{{#* inline "name"}}...{{/inline}}`, `{{> name}}`). Nothing is HTML-escaped: SES does not escape
//! either (`{{{name}}}` is the same as `{{name}}`). A `{{name}}` the data does not have stops the render with SES's words.
// fuzz:parser fuzz_render

use std::collections::BTreeMap;

use serde_json::Value;

/// Why a template did not render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RenderError {
    /// The template is not valid Handlebars.
    Syntax(String),
    /// A value it names is not in the data (SES's `MissingRenderingAttributeException`).
    Missing(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax(why) => f.write_str(why),
            Self::Missing(name) => write!(
                f,
                "Attribute '{name}' is not present in the rendering data."
            ),
        }
    }
}

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Var(String),
    Partial(String),
    Block {
        helper: String,
        arg: String,
        body: Vec<Node>,
        otherwise: Vec<Node>,
    },
}

/// The deepest blocks may nest, so a hostile template cannot exhaust the stack.
const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    rest: &'a str,
    partials: BTreeMap<String, Vec<Node>>,
}

/// A parsed template: its nodes and its inline partials.
struct Parsed {
    nodes: Vec<Node>,
    partials: BTreeMap<String, Vec<Node>>,
}

fn syntax(why: impl Into<String>) -> RenderError {
    RenderError::Syntax(why.into())
}

impl Parser<'_> {
    /// Nodes up to the end, or to a `{{/...}}` or `{{else}}` (which are left for the caller), as `(nodes, stopper)`.
    fn nodes(&mut self, depth: usize) -> Result<(Vec<Node>, Option<String>), RenderError> {
        if depth > MAX_DEPTH {
            return Err(syntax("The template nests blocks too deeply."));
        }
        let mut out = Vec::new();
        loop {
            let Some(open) = self.rest.find("{{") else {
                if !self.rest.is_empty() {
                    out.push(Node::Text(self.rest.to_owned()));
                }
                self.rest = "";
                return Ok((out, None));
            };
            if open > 0 {
                out.push(Node::Text(
                    self.rest.get(..open).unwrap_or_default().to_owned(),
                ));
            }
            let tag = self.tag(open)?;
            match tag.chars().next() {
                Some('/') => return Ok((out, Some(tag))),
                _ if tag == "else" => return Ok((out, Some(tag))),
                Some('!') => {}
                Some('>') => out.push(Node::Partial(
                    tag.trim_start_matches('>')
                        .trim()
                        .trim_matches('"')
                        .to_owned(),
                )),
                Some('#') => {
                    if let Some(node) = self.block(&tag, depth)? {
                        out.push(node);
                    }
                }
                _ => out.push(Node::Var(tag)),
            }
        }
    }

    /// The tag that opens at `open`, its braces taken off, trimmed; `rest` moves past it.
    fn tag(&mut self, open: usize) -> Result<String, RenderError> {
        let after = self.rest.get(open + 2..).unwrap_or_default();
        if let Some(body) = after.strip_prefix("!--") {
            let end = body
                .find("--}}")
                .ok_or_else(|| syntax("A comment is not closed."))?;
            self.rest = body.get(end + 4..).unwrap_or_default();
            return Ok("!".to_owned());
        }
        let triple = after.starts_with('{');
        let close = if triple { "}}}" } else { "}}" };
        let end = after
            .find(close)
            .ok_or_else(|| syntax("A {{ is not closed with }}."))?;
        let inner = after.get(usize::from(triple)..end).unwrap_or_default();
        self.rest = after.get(end + close.len()..).unwrap_or_default();
        Ok(inner
            .trim()
            .trim_start_matches('~')
            .trim_end_matches('~')
            .trim()
            .to_owned())
    }

    /// A block opened by `tag` (`#if x`), read to its close; an inline partial is kept aside and makes no node.
    fn block(&mut self, tag: &str, depth: usize) -> Result<Option<Node>, RenderError> {
        let spec = tag.trim_start_matches('#').trim();
        let inline = spec.strip_prefix('*').map(str::trim);
        let (helper, arg) = match inline {
            Some(s) => (
                "inline",
                s.trim_start_matches("inline")
                    .trim()
                    .trim_matches('"')
                    .to_owned(),
            ),
            None => {
                let mut parts = spec.splitn(2, char::is_whitespace);
                let helper = parts.next().unwrap_or_default();
                (helper, parts.next().unwrap_or_default().trim().to_owned())
            }
        };
        if !matches!(helper, "if" | "unless" | "each" | "with" | "inline") {
            return Err(syntax(format!(
                "The helper {helper} is not one SES templates support."
            )));
        }
        let (body, stop) = self.nodes(depth + 1)?;
        let (otherwise, stop) = if stop.as_deref() == Some("else") {
            self.nodes(depth + 1)?
        } else {
            (Vec::new(), stop)
        };
        if stop.as_deref().map(|s| s.trim_start_matches('/').trim()) != Some(helper) {
            return Err(syntax(format!(
                "The {{{{#{helper}}}}} block is not closed with {{{{/{helper}}}}}."
            )));
        }
        if helper == "inline" {
            self.partials.insert(arg, body);
            return Ok(None);
        }
        Ok(Some(Node::Block {
            helper: helper.to_owned(),
            arg,
            body,
            otherwise,
        }))
    }
}

fn parse(template: &str) -> Result<Parsed, RenderError> {
    let mut p = Parser {
        rest: template,
        partials: BTreeMap::new(),
    };
    let (nodes, stop) = p.nodes(0)?;
    if let Some(s) = stop {
        return Err(syntax(format!("{{{{{s}}}}} has no block to close.")));
    }
    Ok(Parsed {
        nodes,
        partials: p.partials,
    })
}

/// Whether `template` is valid (the check `CreateTemplate` makes).
pub(crate) fn check(template: &str) -> Result<(), RenderError> {
    parse(template).map(drop)
}

/// One level of context: the value, and the loop's data.
#[derive(Clone)]
struct Frame<'v> {
    value: &'v Value,
    index: Option<usize>,
    key: Option<String>,
    last: bool,
}

/// `template` rendered with `data`.
pub(crate) fn render(template: &str, data: &Value) -> Result<String, RenderError> {
    let parsed = parse(template)?;
    let mut out = String::new();
    let stack = vec![Frame {
        value: data,
        index: None,
        key: None,
        last: false,
    }];
    walk(&parsed.nodes, &parsed, &stack, &mut out, 0)?;
    Ok(out)
}

fn walk(
    nodes: &[Node],
    p: &Parsed,
    stack: &[Frame<'_>],
    out: &mut String,
    depth: usize,
) -> Result<(), RenderError> {
    if depth > MAX_DEPTH {
        return Err(syntax("The template's partials nest too deeply."));
    }
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Var(path) => match lookup(stack, path) {
                Some(v) => out.push_str(&text(&v)),
                None => return Err(RenderError::Missing(path.clone())),
            },
            Node::Partial(name) => {
                let body = p
                    .partials
                    .get(name)
                    .ok_or_else(|| syntax(format!("The partial {name} is not defined.")))?;
                walk(body, p, stack, out, depth + 1)?;
            }
            Node::Block {
                helper,
                arg,
                body,
                otherwise,
            } => {
                block(helper, arg, (body, otherwise), p, stack, out, depth)?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn block(
    helper: &str,
    arg: &str,
    (body, otherwise): (&[Node], &[Node]),
    p: &Parsed,
    stack: &[Frame<'_>],
    out: &mut String,
    depth: usize,
) -> Result<(), RenderError> {
    let value = lookup(stack, arg).unwrap_or(Value::Null);
    match helper {
        "if" | "unless" => {
            let pick = if truthy(&value) == (helper == "if") {
                body
            } else {
                otherwise
            };
            walk(pick, p, stack, out, depth + 1)
        }
        "with" if truthy(&value) => {
            let mut inner = stack.to_vec();
            inner.push(Frame {
                value: &value,
                index: None,
                key: None,
                last: false,
            });
            walk(body, p, &inner, out, depth + 1)
        }
        "each" => each(&value, (body, otherwise), p, stack, out, depth),
        _ => walk(otherwise, p, stack, out, depth + 1),
    }
}

fn each(
    value: &Value,
    (body, otherwise): (&[Node], &[Node]),
    p: &Parsed,
    stack: &[Frame<'_>],
    out: &mut String,
    depth: usize,
) -> Result<(), RenderError> {
    let items: Vec<(Option<String>, &Value)> = match value {
        Value::Array(a) => a.iter().map(|v| (None, v)).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (Some(k.clone()), v)).collect(),
        _ => Vec::new(),
    };
    if items.is_empty() {
        return walk(otherwise, p, stack, out, depth + 1);
    }
    let n = items.len();
    for (i, (key, v)) in items.into_iter().enumerate() {
        let mut inner = stack.to_vec();
        inner.push(Frame {
            value: v,
            index: Some(i),
            key,
            last: i + 1 == n,
        });
        walk(body, p, &inner, out, depth + 1)?;
    }
    Ok(())
}

/// The value `path` names: `this`, `.`, `@index`, `../name`, `a.b.c`, or a quoted or numeric literal.
fn lookup(stack: &[Frame<'_>], path: &str) -> Option<Value> {
    let path = path.trim();
    if let Some(lit) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
        return Some(Value::from(lit));
    }
    let mut depth = stack.len().checked_sub(1)?;
    let mut rest = path;
    while let Some(r) = rest.strip_prefix("../") {
        depth = depth.checked_sub(1)?;
        rest = r;
    }
    let frame = stack.get(depth)?;
    match rest {
        "@index" => return frame.index.map(Value::from),
        "@first" => return frame.index.map(|i| Value::from(i == 0)),
        "@last" => return frame.index.map(|_| Value::from(frame.last)),
        "@key" => return frame.key.clone().map(Value::from),
        "this" | "." => return Some(frame.value.clone()),
        _ => {}
    }
    let rest = rest.strip_prefix("this.").unwrap_or(rest);
    let mut at = frame.value;
    for part in rest.split('.') {
        at = match at {
            Value::Object(o) => o.get(part)?,
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at.clone())
}

/// Handlebars' truth: `false`, `null`, `""`, `0` and an empty list are false.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Object(_) => "[object Object]".to_owned(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
