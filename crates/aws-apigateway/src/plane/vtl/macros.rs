//! `#break`, `#stop`, `#define` and `#macro`, read and run as Velocity 1.7 runs them.
//!
//! - `#break` leaves the innermost `#foreach`; outside one it leaves the macro it is in, or the template. `#break($foreach)` is read
//!   the same way. `#stop` ends the template where it stands, keeping what was written.
//! - `#define($block) ... #end` keeps a block; `$block` runs it where it is written, with the variables of that moment.
//! - `#macro(name $a $b) ... #end` defines a macro anywhere in the template, so a call before the definition works; `#name(x y)` or
//!   `#name(x, y)` runs it with its parameters bound to the arguments' values, and the variables it sets are seen afterwards, as
//!   Velocity's global scope has it. A call of a name no macro has is written as text. Macros call each other at most
//!   [`MAX_CALLS`] deep.

use super::eval::Run;
use super::parse::{End, P, R, err};
use super::{Expr, Node};

/// How deep macro calls may nest.
pub(super) const MAX_CALLS: usize = 32;

/// How a run of nodes ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flow {
    Go,
    Break,
    Stop,
}

impl P<'_> {
    /// `#break`, `#stop`, `#define`, `#macro` or a macro call named `name` (its `#` at `start`); `None` when it is text.
    pub(super) fn extra(&mut self, name: &str, start: usize) -> R<Option<Node>> {
        Ok(Some(match name {
            "break" | "stop" => {
                self.scope();
                if name == "stop" {
                    Node::Stop
                } else {
                    Node::Break
                }
            }
            "define" => self.define()?,
            "macro" => self.macro_def()?,
            // WHY: `#name(` that does not read as a call is text, as Velocity writes what it cannot read.
            _ if !name.is_empty() && self.peek() == Some('(') => {
                match self.call(name.to_owned(), start) {
                    Ok(n) => n,
                    Err(_) => return Ok(None),
                }
            }
            _ => return Ok(None),
        }))
    }

    /// The optional `($foreach)` of `#break` or `#stop`, read and dropped.
    pub(super) fn scope(&mut self) {
        let save = self.i;
        if self.eat("(") {
            self.ws();
            let read = self.reference().ok().flatten().is_some();
            self.ws();
            if !(read && self.eat(")")) {
                self.i = save;
            }
        }
    }

    /// `#define($name) ... #end`.
    pub(super) fn define(&mut self) -> R<Node> {
        self.ws();
        if !self.eat("(") {
            return err("#define needs (");
        }
        self.ws();
        let Some((name, _)) = self.reference()? else {
            return err("#define needs a reference");
        };
        self.ws();
        if !self.eat(")") {
            return err("#define needs )");
        }
        match self.block()? {
            (body, End::Stop) => Ok(Node::Define(name.root, body)),
            _ => err("#define without #end"),
        }
    }

    /// `#macro(name $a $b) ... #end`.
    pub(super) fn macro_def(&mut self) -> R<Node> {
        self.ws();
        if !self.eat("(") {
            return err("#macro needs (");
        }
        self.ws();
        let name: String = self
            .rest()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if name.is_empty() {
            return err("#macro needs a name");
        }
        self.i += name.len();
        let mut params = Vec::new();
        loop {
            self.ws();
            if self.eat(")") {
                break;
            }
            if self.eat(",") {
                continue;
            }
            match self.reference()? {
                Some((r, _)) if r.path.is_empty() => params.push(r.root),
                _ => return err(format!("#macro {name}: a parameter is not a $name")),
            }
        }
        match self.block()? {
            (body, End::Stop) => Ok(Node::Macro(name, params, body)),
            _ => err(format!("#macro {name} without #end")),
        }
    }

    /// `#name(args)`, the cursor at its `(`; `start` is its `#`.
    pub(super) fn call(&mut self, name: String, start: usize) -> R<Node> {
        self.i += 1;
        let mut args: Vec<Expr> = Vec::new();
        loop {
            self.ws();
            if self.eat(")") {
                break;
            }
            if self.eat(",") {
                continue;
            }
            if self.peek().is_none() {
                return err("a macro call's ) is missing");
            }
            args.push(self.expr()?);
        }
        let text = self.s.get(start..self.i).unwrap_or_default().to_owned();
        Ok(Node::Call(name, args, text))
    }
}

impl Run<'_> {
    /// Every `#macro` of the template, before it runs: a call may come before its definition.
    pub(super) fn register(&mut self, nodes: &[Node]) {
        for n in nodes {
            match n {
                Node::Macro(name, params, body) => {
                    self.macros
                        .insert(name.clone(), (params.clone(), body.clone()));
                    self.register(body);
                }
                Node::If(arms, otherwise) => {
                    for (_, body) in arms {
                        self.register(body);
                    }
                    if let Some(body) = otherwise {
                        self.register(body);
                    }
                }
                Node::Foreach(_, _, body) | Node::Define(_, body) => self.register(body),
                _ => {}
            }
        }
    }

    /// A macro's call; its text when no macro has the name.
    pub(super) fn call(
        &mut self,
        name: &str,
        args: &[Expr],
        text: &str,
        out: &mut String,
    ) -> R<Flow> {
        let Some((params, body)) = self.macros.get(name).cloned() else {
            out.push_str(text);
            return Ok(Flow::Go);
        };
        if self.calls >= MAX_CALLS {
            return err(format!(
                "macro {name}: calls nest more than {MAX_CALLS} deep"
            ));
        }
        self.step()?;
        let values = args.iter().map(|a| self.expr(a)).collect::<R<Vec<_>>>()?;
        let saved: Vec<_> = params
            .iter()
            .zip(values)
            .map(|(p, v)| (p.clone(), self.env.vars.insert(p.clone(), v)))
            .collect();
        self.calls += 1;
        let flow = self.nodes(&body, out);
        self.calls -= 1;
        for (p, before) in saved {
            match before {
                Some(v) => self.env.vars.insert(p, v),
                None => self.env.vars.remove(&p),
            };
        }
        Ok(match flow? {
            Flow::Stop => Flow::Stop,
            Flow::Go | Flow::Break => Flow::Go,
        })
    }

    /// `$name` of a `#define`: its block run now, as text.
    pub(super) fn defined(&mut self, name: &str) -> R<Option<String>> {
        let Some(body) = self.defines.get(name).cloned() else {
            return Ok(None);
        };
        if self.calls >= MAX_CALLS {
            return err(format!("#define {name}: it runs itself too deep"));
        }
        let mut s = String::new();
        self.calls += 1;
        let flow = self.nodes(&body, &mut s);
        self.calls -= 1;
        flow?;
        Ok(Some(s))
    }
}
