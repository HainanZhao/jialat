use crate::syntax::Reduction;
use crate::syntax::{Expr, Item, Program, Records, Statement, Stmt, Ty};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Contract {
    pub reductions: BTreeMap<usize, Item>,
    pub uses: BTreeMap<String, BTreeSet<String>>,
    pub errors: BTreeSet<&'static str>,
    pub kernels: BTreeSet<String>,
}
pub fn builtins(records: &mut Records) -> Result<()> {
    use Ty::*;
    for (name, fields) in [
        (
            "FileStat",
            vec![("path", String), ("bytes", Int), ("directory", Bool)],
        ),
        (
            "Excerpt",
            vec![("path", String), ("first", Int), ("text", String)],
        ),
        (
            "Manifest",
            vec![
                ("path", String),
                ("adapter", String),
                ("actions", String.list()),
            ],
        ),
        (
            "Memory",
            vec![
                ("totalBytes", Int),
                ("availableBytes", Int),
                ("usedBytes", Int),
            ],
        ),
        (
            "Change",
            vec![
                ("path", String),
                ("index", String),
                ("worktree", String),
                ("untracked", Bool),
                ("original", String),
            ],
        ),
        ("Commit", vec![("id", String), ("subject", String)]),
        ("Diff", vec![("paths", String.list()), ("text", String)]),
        (
            "Run",
            vec![
                ("exitCode", Int),
                ("timedOut", Bool),
                ("stdout", String),
                ("stderr", String),
                ("complete", Bool),
            ],
        ),
        ("FileInfo", vec![("path", String), ("bytes", Int)]),
        (
            "Disk",
            vec![
                ("totalBytes", Int),
                ("freeBytes", Int),
                ("availableBytes", Int),
            ],
        ),
        (
            "Temperature",
            vec![("available", Bool), ("celsius", Array), ("source", String)],
        ),
        (
            "SystemInfo",
            vec![
                ("platform", String),
                ("architecture", String),
                ("parallelism", Int),
            ],
        ),
        (
            "Schedule",
            vec![("entry", String), ("installed", Bool), ("changed", Bool)],
        ),
    ] {
        let schema = fields
            .into_iter()
            .map(|(key, ty)| (key.into(), (ty, None)))
            .collect();
        ensure!(
            records.insert(name.into(), schema).is_none(),
            "reserved type {name}"
        );
    }
    Ok(())
}

pub fn validate(records: &Records, ty: &Ty, v: &mut Value, path: &str) -> Result<()> {
    let ok = match ty {
        Ty::Json => true,
        Ty::Int => v.is_i64(),
        Ty::String => v.is_string(),
        Ty::Float => {
            if let Some(f) = v.as_f64() {
                *v = serde_json::json!(f);
                true
            } else {
                false
            }
        }
        Ty::Bool => v.is_boolean(),
        Ty::List(_) | Ty::Array => {
            let elem = ty.element()?;
            let rows = v
                .as_array_mut()
                .with_context(|| format!("{path}: expected {}", ty.name()))?;
            for (i, row) in rows.iter_mut().enumerate() {
                validate(records, &elem, row, &format!("{path}[{i}]"))?;
            }
            true
        }
        Ty::Record(n) => {
            let fields = records
                .get(n)
                .with_context(|| format!("unknown type {n}"))?;
            let obj = v
                .as_object_mut()
                .with_context(|| format!("{path}: expected {n}"))?;
            for key in obj.keys() {
                ensure!(fields.contains_key(key), "{path}.{key}: unknown field");
            }
            for (name, (field, default)) in fields {
                if let Some(value) = default {
                    obj.entry(name.clone()).or_insert_with(|| value.clone());
                }
                let value = obj
                    .get_mut(name)
                    .with_context(|| format!("{path}.{name}: missing field"))?;
                validate(records, field, value, &format!("{path}.{name}"))?;
            }
            true
        }
        _ => false,
    };
    ensure!(ok, "{path}: expected {}", ty.name());
    Ok(())
}

fn known(records: &Records, t: &Ty) -> Result<()> {
    if let Ty::Record(n) = t {
        ensure!(records.contains_key(n), "unknown record '{n}'")
    }
    if let Ty::List(t) = t {
        known(records, t)?
    }
    Ok(())
}

struct Checker<'a> {
    item: &'a Item,
    program: &'a Program,
    names: BTreeMap<String, Ty>,
    mutable: BTreeSet<String>,
    info: Contract,
    inline: bool,
}
impl Checker<'_> {
    fn bind(&mut self, name: &str, ty: Ty) -> Result<()> {
        ensure!(
            name != "json" && !self.item.needs.contains_key(name) && !self.names.contains_key(name),
            "duplicate or reserved binding '{name}'"
        );
        self.names.insert(name.into(), ty);
        Ok(())
    }
    fn expect(&mut self, expr: &Expr, ty: &Ty) -> Result<()> {
        if let Expr::List(rows) = expr {
            if rows.is_empty() {
                ty.element()?;
                return Ok(());
            }
        }
        let actual = self.expr(expr, false)?;
        ensure!(
            &actual == ty,
            "expected {}, got {}",
            ty.name(),
            actual.name()
        );
        Ok(())
    }
    fn method(&mut self, name: &str, op: &str, args: &[Expr]) -> Result<Ty> {
        let pure = matches!(name, "json" | "text");
        let kind = if pure {
            name
        } else {
            self.item
                .needs
                .get(name)
                .with_context(|| format!("missing handle '{name}'"))?
                .as_str()
        };
        let spec = crate::catalog::find(kind, op)
            .with_context(|| format!("unknown operation {kind}.{op}"))?;
        let params = &spec.args;
        ensure!(
            params.len() == args.len(),
            "wrong argument count for {name}.{op}"
        );
        for (arg, (_, ty, _)) in args.iter().zip(params) {
            if *ty == Ty::Json {
                ensure!(
                    self.expr(arg, false)? != Ty::Hits,
                    "expected a complete value"
                );
                self.info.errors.insert(if op == "at" {
                    "DecodeError"
                } else {
                    "EncodeError"
                });
            } else {
                self.expect(arg, ty)?;
            }
        }
        if pure {
            return Ok(spec.result.clone());
        }
        self.info
            .uses
            .entry(name.into())
            .or_default()
            .insert(op.into());
        self.info.errors.insert("IOError");
        Ok(spec.result.clone())
    }
    fn collection(&mut self, e: &Expr, reduce: Option<(Reduction, usize)>) -> Result<Ty> {
        let Expr::Collect(body, name, source, guard) = e else {
            unreachable!()
        };
        let ty = self.expr(source, false)?.element()?;
        self.bind(name, ty.clone())?;
        if let Some(pred) = guard {
            self.expect(pred, &Ty::Bool)?;
        }
        let out = self.expr(body, false)?;
        ensure!(out != Ty::Hits, "use count() on search results");
        self.names.remove(name);
        if let Some((kind, id)) = reduce {
            if ty == Ty::Float {
                if let Some(kernel) =
                    crate::jit::reduction(id, kind, body, name, guard.as_deref(), &self.names)
                {
                    self.info.kernels.insert(kernel.name.clone());
                    self.info.reductions.insert(id, kernel);
                }
            }
        }
        Ok(out.list())
    }
    fn expr(&mut self, e: &Expr, propagate: bool) -> Result<Ty> {
        use Expr::*;
        let fallible = matches!(e, Decode(..)) || matches!(e,Method(n,..) if n!="text");
        ensure!(
            !fallible || propagate || self.inline,
            "fallible operation requires try"
        );
        ensure!(!propagate || fallible, "try expects a fallible call");
        if !self.item.task {
            ensure!(
                matches!(e, Var(_) | Num(_) | Int(_) | Neg(_) | Binary(..)),
                "unsupported kernel expression"
            );
        }
        Ok(match e {
            Var(n) => self
                .names
                .get(n)
                .with_context(|| format!("unknown binding '{n}'"))?
                .clone(),
            Str(_) => Ty::String,
            Num(_) => Ty::Float,
            Int(_) => {
                if self.item.task {
                    Ty::Int
                } else {
                    Ty::Float
                }
            }
            Bool(_) => Ty::Bool,
            Neg(v) => {
                let t = self.expr(v, false)?;
                ensure!(
                    matches!(t, Ty::Float | Ty::Int),
                    "negation expects a number"
                );
                t
            }
            Not(v) => {
                self.expect(v, &Ty::Bool)?;
                Ty::Bool
            }
            Binary(op, l, r) => {
                let a = self.expr(l, false)?;
                let b = self.expr(r, false)?;
                if !self.item.task {
                    ensure!(
                        a == Ty::Float && b == Ty::Float,
                        "expected float64 operands"
                    );
                }
                ensure!(a == b, "cannot combine {} and {}", a.name(), b.name());
                match op.as_str() {
                    "and" | "or" => {
                        ensure!(a == Ty::Bool, "logical operands must be bool");
                        Ty::Bool
                    }
                    "==" | "!=" => {
                        ensure!(
                            matches!(a, Ty::String | Ty::Int | Ty::Bool | Ty::Float),
                            "expected scalar operands"
                        );
                        Ty::Bool
                    }
                    "+" if a == Ty::String => Ty::String,
                    _ => {
                        ensure!(matches!(a, Ty::Int | Ty::Float), "expected numbers");
                        if matches!(op.as_str(), "+" | "-" | "*" | "/") {
                            a
                        } else {
                            Ty::Bool
                        }
                    }
                }
            }
            Call(n, args) => {
                let f = self
                    .program
                    .items
                    .iter()
                    .find(|f| &f.name == n && !f.task)
                    .with_context(|| format!("unknown numeric function '{n}'"))?;
                ensure!(
                    args.len() == f.params.len(),
                    "wrong argument count for '{n}'"
                );
                for (arg, (_, ty)) in args.iter().zip(&f.params) {
                    if *ty == Ty::Float && matches!(arg, Int(_)) {
                        continue;
                    }
                    self.expect(arg, ty)?
                }
                self.info.kernels.insert(n.clone());
                Ty::Float
            }
            Method(n, m, args) => self.method(n, m, args)?,
            Field(x, key) => {
                let ty = self.expr(x, false)?;
                match ty {
                    Ty::Document if matches!(key.as_str(), "text" | "path") => Ty::String,
                    Ty::Record(n) => self.program.records[&n]
                        .get(key)
                        .with_context(|| format!("unknown field {n}.{key}"))?
                        .0
                        .clone(),
                    _ => bail!("{} has no field '{key}'", ty.name()),
                }
            }
            Decode(ty, x) => {
                known(&self.program.records, ty)?;
                self.expect(x, &Ty::String)?;
                self.info.errors.insert("DecodeError");
                ty.clone()
            }
            Reduce(kind, id, x) => {
                let t = if matches!(x.as_ref(), Collect(..)) {
                    self.collection(x, Some((*kind, *id)))?
                } else {
                    self.expr(x, false)?
                };
                if *kind == Reduction::Sum {
                    ensure!(t == Ty::Array, "sum() expects float64[]");
                    return Ok(Ty::Float);
                }
                ensure!(
                    matches!(t, Ty::Hits | Ty::List(_) | Ty::Array),
                    "count() expects an array"
                );
                Ty::Int
            }
            Try(x) => self.expr(x, true)?,
            List(values) => {
                let first = values
                    .first()
                    .context("empty array requires a type annotation")?;
                let ty = self.expr(first, false)?;
                ensure!(ty != Ty::Hits, "use count() on search results");
                for value in &values[1..] {
                    self.expect(value, &ty)?;
                }
                ty.list()
            }
            Index(x, i) => {
                let ty = self.expr(x, false)?.element()?;
                self.expect(i, &Ty::Int)?;
                ty
            }
            Collect(..) => self.collection(e, None)?,
            Output(fields) => {
                let mut types = BTreeMap::new();
                for (key, value) in fields {
                    let t = self.expr(value, false)?;
                    ensure!(t != Ty::Hits, "use count() on search results");
                    ensure!(
                        types.insert(key.clone(), t).is_none(),
                        "duplicate field {key}"
                    );
                }
                Ty::Output(types)
            }
            Record(n, fields) => {
                let schema = self
                    .program
                    .records
                    .get(n)
                    .with_context(|| format!("unknown record {n}"))?;
                let mut seen = BTreeSet::new();
                for (key, val) in fields {
                    ensure!(seen.insert(key), "duplicate field {key}");
                    let (ty, _) = schema
                        .get(key)
                        .with_context(|| format!("unknown field {n}.{key}"))?;
                    self.expect(val, ty)?;
                }
                for (name, (_, default)) in schema {
                    ensure!(
                        seen.contains(name) || default.is_some(),
                        "missing field {n}.{name}"
                    );
                }
                Ty::Record(n.clone())
            }
        })
    }
    fn block(&mut self, stmts: &[Stmt], in_loop: bool) -> Result<()> {
        let saved = (self.names.clone(), self.mutable.clone());
        for (line, s) in stmts {
            self.statement(s, in_loop)
                .with_context(|| format!("line {line}"))?;
        }
        (self.names, self.mutable) = saved;
        Ok(())
    }
    fn statement(&mut self, s: &Statement, in_loop: bool) -> Result<()> {
        use Statement::*;
        match s {
            Let(n, ann, x) => {
                let ty = if let Some(t) = ann {
                    known(&self.program.records, t)?;
                    self.expect(x, t)?;
                    t.clone()
                } else {
                    self.expr(x, false)?
                };
                ensure!(
                    self.item.task || ty == Ty::Float,
                    "kernel locals must be float64"
                );
                self.bind(n, ty)?;
                self.mutable.insert(n.clone());
            }
            Set(n, x) => {
                ensure!(self.mutable.contains(n), "'{n}' is undeclared or read-only");
                self.expect(x, &self.names[n].clone())?;
            }
            Loop(it, source, body) => {
                ensure!(
                    self.item.task || !in_loop,
                    "nested kernel loops unsupported"
                );
                let t = self
                    .names
                    .get(source)
                    .with_context(|| format!("unknown array {source}"))?
                    .element()?;
                self.bind(it, t)?;
                self.block(body, true)?;
                self.names.remove(it);
            }
            If(cond, yes, no) => {
                self.expect(cond, &Ty::Bool)?;
                self.block(yes, in_loop)?;
                self.block(no, in_loop)?;
            }
            While(cond, body) => {
                ensure!(self.item.task, "while is task-only");
                self.expect(cond, &Ty::Bool)?;
                self.block(body, true)?;
            }
            Break | Continue => ensure!(in_loop && self.item.task, "expected a task loop"),
            Effect(expr) => {
                let call = if let Expr::Try(x) = expr {
                    x.as_ref()
                } else {
                    expr
                };
                ensure!(
                    matches!(call,Expr::Method(_,m,_) if matches!(m.as_str(),"writeJson"|"install"|"create"|"copy")),
                    "only writes or installs can discard a result"
                );
                self.expr(expr, false)?;
            }
        }
        Ok(())
    }
}

pub fn check(program: &Program, inline: bool) -> Result<(&Item, Ty, Contract)> {
    let mut names = BTreeSet::new();
    let mut selected = None;
    for fields in program.records.values() {
        for (ty, default) in fields.values() {
            known(&program.records, ty)?;
            if let Some(v) = default {
                validate(&program.records, ty, &mut v.clone(), "default")?;
            }
        }
    }
    for item in &program.items {
        ensure!(
            names.insert(&item.name),
            "duplicate declaration '{}'",
            item.name
        );
        for kind in item.needs.values() {
            ensure!(
                crate::catalog::HANDLES.iter().any(|h| h.1 == kind),
                "unsupported handle type {kind}"
            );
        }
        let mut c = Checker {
            item,
            program,
            names: BTreeMap::new(),
            mutable: BTreeSet::new(),
            info: Contract::default(),
            inline: inline || item.name == "$script",
        };
        for (name, ty) in &item.params {
            ensure!(
                item.task || matches!(ty, Ty::Float | Ty::Array),
                "kernel parameter must be float64 or float64[]"
            );
            known(&program.records, ty)?;
            if let Some(v) = item.defaults.get(name) {
                validate(&program.records, ty, &mut v.clone(), name)?;
            }
            c.bind(name, ty.clone())?;
        }
        for (line, s) in &item.body {
            c.statement(s, false)
                .with_context(|| format!("line {line}"))?;
        }
        let ty = c
            .expr(&item.result, false)
            .with_context(|| format!("line {}", item.line))?;
        if !item.task {
            ensure!(ty == Ty::Float, "numeric function must return float64");
            c.info.kernels.insert(item.name.clone());
        }
        if item.task || program.items.len() == 1 {
            ensure!(selected.is_none(), "expected one entry task");
            selected = Some((item, ty, c.info));
        }
    }
    selected.context("declare one task or a single numeric function")
}
