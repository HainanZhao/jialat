// Lower pure, checked integer and boolean loop bodies to a small slot machine.
// Reject the entire plan before taking a step if anything needs the evaluator.
mod native;
mod push;
mod text;
pub(crate) use native::Cache;
#[cfg(test)]
pub(crate) fn native_calls() -> usize {
    native::COUNT.get()
}
#[cfg(test)]
pub(crate) fn force_native(enabled: bool) {
    native::FORCE.set(enabled);
}
use crate::{
    rows::{Column, Rows},
    runtime::Data,
    syntax::{Expr, Statement, Stmt, Ty},
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int,
    Bool,
}

fn scalar(v: &Value) -> Option<(Kind, i64)> {
    if let Some(n) = v.as_i64() {
        Some((Kind::Int, n))
    } else {
        v.as_bool().map(|b| (Kind::Bool, b as i64))
    }
}

enum Input<'a> {
    List(&'a [Value], Kind),
    Packed(&'a Column),
    Table(&'a Rows),
}

impl<'a> Input<'a> {
    fn prepare(data: &'a Data) -> Option<Self> {
        match data {
            Data::Packed(xs) if xs.len() > 0 => Some(Self::Packed(xs)),
            Data::Table(t) if t.len() > 0 => Some(Self::Table(t)),
            Data::Val(v) => {
                let xs = v.as_array()?;
                let kind = scalar(xs.first()?)?.0;
                Some(Self::List(xs, kind))
            }
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::List(xs, _) => xs.len(),
            Self::Table(t) => t.len(),
            Self::Packed(xs) => xs.len(),
        }
    }
    fn column(&self, col: usize) -> Option<Source<'a>> {
        let column = match self {
            Self::List(xs, kind) => return Some(Source::Values(xs, *kind)),
            Self::Table(t) => t.data(col),
            Self::Packed(xs) => xs,
        };
        match column {
            Column::Int(xs) => Some(Source::Ints(xs)),
            Column::Bool(xs) => Some(Source::Bools(xs)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Ints(&'a [i64]),
    Bools(&'a [u8]),
    Values(&'a [Value], Kind),
}

impl Source<'_> {
    fn kind(&self) -> Kind {
        match self {
            Self::Ints(_) => Kind::Int,
            Self::Bools(_) => Kind::Bool,
            Self::Values(_, k) => *k,
        }
    }
    fn load(&self, i: usize) -> i64 {
        match self {
            Self::Ints(xs) => xs[i],
            Self::Bools(xs) => i64::from(xs[i]),
            Self::Values(xs, _) => scalar(&xs[i]).expect("checked input").1,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Slot {
    index: usize,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

#[derive(Clone, PartialEq)]
enum Step {
    Copy(usize, usize),
    Neg(usize, usize, usize),
    Binary(usize, Op, usize, usize, usize),
    // Only statement branches introduce another source line in diagnostics.
    Branch(usize, Vec<Step>, Vec<Step>, Option<usize>),
}

struct Plan<'a, 'env> {
    input: Input<'a>,
    slots: Vec<i64>,
    columns: Vec<(usize, Slot, Source<'a>)>,
    changed: HashMap<&'a str, Slot>,
    names: HashMap<&'a str, Slot>,
    capture: &'env dyn Fn(&str) -> Option<(Kind, i64)>,
    item: &'a str,
}

impl<'a, 'env> Plan<'a, 'env> {
    fn new(
        item: &'a str,
        input: Input<'a>,
        capture: &'env dyn Fn(&str) -> Option<(Kind, i64)>,
    ) -> Self {
        Self {
            input,
            slots: vec![],
            columns: vec![],
            changed: HashMap::new(),
            names: HashMap::new(),
            capture,
            item,
        }
    }

    fn slot(&mut self, kind: Kind, value: i64) -> Slot {
        let index = self.slots.len();
        self.slots.push(value);
        Slot { index, kind }
    }

    fn column(&mut self, col: usize) -> Option<Slot> {
        if let Some((_, slot, _)) = self.columns.iter().find(|(c, _, _)| *c == col) {
            return Some(*slot);
        }
        let source = self.input.column(col)?;
        let slot = self.slot(source.kind(), 0);
        self.columns.push((col, slot, source));
        Some(slot)
    }

    fn resolve(&mut self, name: &'a str) -> Option<Slot> {
        if let Some(slot) = self.names.get(name) {
            return Some(*slot);
        }
        if name == self.item {
            if matches!(self.input, Input::Table(_)) {
                return None;
            }
            return self.column(0);
        }
        let (kind, n) = (self.capture)(name)?;
        let slot = self.slot(kind, n);
        self.names.insert(name, slot);
        Some(slot)
    }

    fn expr(&mut self, expr: &'a Expr, code: &mut Vec<Step>, line: usize) -> Option<Slot> {
        use Expr::*;
        match expr {
            Var(name) => self.resolve(name),
            Int(n) => Some(self.slot(Kind::Int, *n)),
            Bool(b) => Some(self.slot(Kind::Bool, *b as i64)),
            Field(row, key) if matches!(row.as_ref(), Var(n) if n.as_str() == self.item) => {
                let Input::Table(table) = self.input else {
                    return None;
                };
                self.column(table.column(key))
            }
            Neg(x) => {
                let a = self.expr(x, code, line)?;
                let dst = self.slot(Kind::Int, 0);
                code.push(Step::Neg(dst.index, a.index, line));
                Some(dst)
            }
            Not(x) => {
                let a = self.expr(x, code, line)?;
                let zero = self.slot(Kind::Bool, 0);
                let dst = self.slot(Kind::Bool, 0);
                code.push(Step::Binary(dst.index, Op::Eq, a.index, zero.index, line));
                Some(dst)
            }
            Binary(op, l, r) if op == "and" || op == "or" => {
                let a = self.expr(l, code, line)?;
                let dst = self.slot(Kind::Bool, 0);
                code.push(Step::Copy(dst.index, a.index));
                let mut right = vec![];
                let b = self.expr(r, &mut right, line)?;
                right.push(Step::Copy(dst.index, b.index));
                let (yes, no) = if op == "and" {
                    (right, vec![])
                } else {
                    (vec![], right)
                };
                code.push(Step::Branch(a.index, yes, no, None));
                Some(dst)
            }
            Binary(op, l, r) => {
                let op = match op.as_str() {
                    "+" => Op::Add,
                    "-" => Op::Sub,
                    "*" => Op::Mul,
                    "/" => Op::Div,
                    "==" => Op::Eq,
                    "!=" => Op::Ne,
                    "<" => Op::Lt,
                    ">" => Op::Gt,
                    "<=" => Op::Le,
                    ">=" => Op::Ge,
                    _ => return None,
                };
                let a = self.expr(l, code, line)?;
                let b = self.expr(r, code, line)?;
                let kind = match op {
                    Op::Add | Op::Sub | Op::Mul | Op::Div => Kind::Int,
                    _ => Kind::Bool,
                };
                let dst = self.slot(kind, 0);
                code.push(Step::Binary(dst.index, op, a.index, b.index, line));
                Some(dst)
            }
            _ => None,
        }
    }

    fn block(&mut self, body: &'a [Stmt]) -> Option<Vec<Step>> {
        let mut code = vec![];
        for (line, s) in body {
            match s {
                Statement::Let(name, None | Some(Ty::Int | Ty::Bool), expr) => {
                    let src = self.expr(expr, &mut code, *line)?;
                    let dst = self.slot(src.kind, 0);
                    self.names.insert(name, dst);
                    code.push(Step::Copy(dst.index, src.index));
                }
                Statement::Set(name, expr) => {
                    let dst = self.resolve(name)?;
                    let src = self.expr(expr, &mut code, *line)?;
                    if src.kind != dst.kind {
                        return None;
                    }
                    if (self.capture)(name).is_some() {
                        self.changed.insert(name, dst);
                    }
                    code.push(Step::Copy(dst.index, src.index));
                }
                Statement::If(test, a, b) => {
                    let condition = self.expr(test, &mut code, *line)?;
                    let yes = self.block(a)?;
                    let no = self.block(b)?;
                    code.push(Step::Branch(condition.index, yes, no, Some(*line)));
                }
                _ => return None,
            }
        }
        for (_, s) in body {
            if let Statement::Let(name, _, _) = s {
                self.names.remove(name.as_str());
            }
        }
        Some(code)
    }

    fn run(&mut self, code: &[Step], remaining: &mut usize) -> Result<()> {
        for i in 0..self.input.len() {
            *remaining = remaining
                .checked_sub(1)
                .context("task iteration budget exhausted")?;
            for &(_, slot, source) in &self.columns {
                self.slots[slot.index] = source.load(i);
            }
            execute(code, &mut self.slots)?;
        }
        Ok(())
    }
}

fn execute(code: &[Step], slots: &mut [i64]) -> Result<()> {
    for step in code {
        match *step {
            Step::Copy(to, from) => slots[to] = slots[from],
            Step::Neg(to, x, line) => {
                slots[to] = slots[x]
                    .checked_neg()
                    .with_context(|| format!("line {line}: integer overflow"))?;
            }
            Step::Binary(to, op, x, y, line) => {
                let (a, b) = (slots[x], slots[y]);
                slots[to] = match op {
                    Op::Add => a.checked_add(b),
                    Op::Sub => a.checked_sub(b),
                    Op::Mul => a.checked_mul(b),
                    Op::Div => a.checked_div(b),
                    Op::Eq => Some((a == b) as i64),
                    Op::Ne => Some((a != b) as i64),
                    Op::Lt => Some((a < b) as i64),
                    Op::Gt => Some((a > b) as i64),
                    Op::Le => Some((a <= b) as i64),
                    Op::Ge => Some((a >= b) as i64),
                }
                .with_context(|| format!("line {line}: integer overflow or division by zero"))?;
            }
            Step::Branch(test, ref yes, ref no, line) => {
                let result = execute(if slots[test] != 0 { yes } else { no }, slots);
                if let Some(line) = line {
                    result.with_context(|| format!("line {line}"))?;
                } else {
                    result?;
                }
            }
        }
    }
    Ok(())
}

// Inspection has types but no argument lengths or storage. Lower against
// empty columns using the actual planner; never claim an invocation compiled.
pub(crate) fn mode(
    item: &str,
    body: &[Stmt],
    names: &std::collections::BTreeMap<String, Ty>,
    records: &crate::syntax::Records,
) -> Option<&'static str> {
    let ty = names.get(item)?;
    let schema = match ty {
        Ty::String => Value::Array(Vec::new()).into(),
        Ty::Float => Data::Array(Default::default()),
        Ty::Int | Ty::Bool => Data::Packed(Column::new(ty, 0)?.into()),
        Ty::Record(name) if name != "Run" => Data::Table(Rows::new(records.get(name)?, 0)?.into()),
        _ => return None,
    };
    if push::plan(item, body, &schema).is_some() {
        return Some("specialized");
    }
    let input = match &schema {
        Data::Val(_) => return text::plan(item, body).map(|_| "specialized"),
        Data::Packed(column) => Input::Packed(column),
        Data::Table(table) => {
            if let Some(plan) = text::plan(item, body) {
                return plan.supports(table).then_some("specialized");
            }
            Input::Table(table)
        }
        _ => return None,
    };
    let capture = |name: &str| match names.get(name)? {
        Ty::Int => Some((Kind::Int, 0)),
        Ty::Bool => Some((Kind::Bool, 0)),
        _ => None,
    };
    let mut plan = Plan::new(item, input, &capture);
    plan.block(body)?;
    native::supported(&plan).then_some("adaptive")
}

pub fn try_run(
    item: &str,
    data: &Data,
    body: &[Stmt],
    env: &mut crate::runtime::Frame<'_>,
    remaining: &mut usize,
    engine: &mut Option<crate::jit::Engine>,
) -> Option<Result<()>> {
    if let Some(plan) = push::plan(item, body, data) {
        return plan.run(data, env, remaining);
    }
    if let Some(plan) = text::plan(item, body) {
        return plan.run(data, env, remaining);
    }
    let capture = |name: &str| match env.get(name)? {
        Data::Int(n) => Some((Kind::Int, *n)),
        Data::Bool(b) => Some((Kind::Bool, i64::from(*b))),
        _ => None,
    };
    let mut plan = Plan::new(item, Input::prepare(data)?, &capture);
    let code = plan.block(body)?;
    // A JSON-backed list can be nullable. Check the reachable elements
    // before committing to a slot kind. Never scan beyond the step budget
    // or scan at all for unsupported bodies such as an early break.
    if let Input::List(xs, kind) = plan.input {
        if !plan.columns.is_empty()
            && !xs
                .iter()
                .take(*remaining)
                .all(|v| scalar(v).is_some_and(|(k, _)| k == kind))
        {
            return None;
        }
    }
    match native::run(&mut plan, &code, remaining, engine) {
        Err(err) => return Some(Err(err)),
        Ok(true) => (),
        Ok(false) => {
            if let Err(err) = plan.run(&code, remaining) {
                return Some(Err(err));
            }
        }
    }
    let Plan { changed, slots, .. } = plan;
    for (name, slot) in changed {
        let n = slots[slot.index];
        let value = match slot.kind {
            Kind::Bool => Data::Bool(n != 0),
            Kind::Int => Data::Int(n),
        };
        *env.get_mut(name).unwrap() = value;
    }
    Some(Ok(()))
}
