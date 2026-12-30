// Lower checked scalar and text loop bodies to a small slot machine.
// Reject the entire plan before taking a step if anything needs the evaluator.
mod condition;
mod native;
mod push;
mod text;
pub(crate) use condition::{try_while, while_mode};
pub(crate) use native::Cache;
use text::{Action, Bindings, Text};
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
    Text,
}

fn scalar(v: &Value) -> Option<(Kind, i64)> {
    if let Some(n) = v.as_i64() {
        Some((Kind::Int, n))
    } else {
        v.as_bool().map(|b| (Kind::Bool, b as i64))
    }
}

enum Input<'a> {
    While,
    List(&'a [Value], Kind),
    Lines(Text<'a>, usize),
    Packed(&'a Column),
    Table(&'a Rows),
}

impl<'a> Input<'a> {
    fn prepare(data: &'a Data) -> Option<Self> {
        match data {
            Data::Packed(xs) if xs.len() > 0 => Some(Self::Packed(xs)),
            Data::Table(t) if t.len() > 0 => Some(Self::Table(t)),
            Data::Selected(xs, _) => Some(Self::Lines(Text::Selected(xs), xs.len())),
            Data::Val(v) | Data::Tagged(v, _) => {
                let xs = v.as_array()?;
                if xs.first()?.is_string() {
                    return Some(Self::Lines(Text::Lines(xs), xs.len()));
                }
                let kind = scalar(xs.first()?)?.0;
                Some(Self::List(xs, kind))
            }
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::While => 0,
            Self::Lines(_, n) => *n,
            Self::List(xs, _) => xs.len(),
            Self::Table(t) => t.len(),
            Self::Packed(xs) => xs.len(),
        }
    }
    fn column(&self, col: usize) -> Option<Source<'a>> {
        let column = match self {
            Self::Lines(..) | Self::While => return None,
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
    Test(usize, usize),
    Extra(Action),
    Copy(usize, usize),
    Neg(usize, usize, usize),
    Binary(usize, Op, usize, usize, usize),
    // Only statement branches introduce another source line in diagnostics.
    Branch(usize, Vec<Step>, Vec<Step>, Option<usize>),
}

struct Plan<'a> {
    input: Input<'a>,
    slots: Vec<i64>,
    columns: Vec<(usize, Slot, Source<'a>)>,
    changed: HashMap<&'a str, Slot>,
    names: HashMap<&'a str, Slot>,
    bindings: Bindings<'a>,
    extra: text::State<'a>,
    budget: usize,
    item: &'a str,
}

impl<'a> Plan<'a> {
    fn new(item: &'a str, input: Input<'a>, bindings: Bindings<'a>, budget: usize) -> Self {
        Self {
            input,
            slots: vec![],
            columns: vec![],
            changed: HashMap::new(),
            names: HashMap::new(),
            bindings,
            budget,
            extra: text::State::default(),
            item,
        }
    }

    fn extended(&self) -> bool {
        matches!(self.input, Input::While)
            || !self.extra.sources.is_empty()
            || !self.extra.arrays.is_empty()
    }
    fn valid(&self) -> bool {
        match self.input {
            Input::Lines(Text::Lines(xs), _) => xs.iter().take(self.budget).all(Value::is_string),
            Input::List(xs, kind) if !self.columns.is_empty() => xs
                .iter()
                .take(self.budget)
                .all(|v| scalar(v).is_some_and(|(k, _)| k == kind)),
            _ => true,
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
        if let Input::Lines(text, _) = self.input {
            return Some(self.text(text));
        }
        if let Input::Table(table) = self.input {
            if let Column::Text(values) = table.data(col) {
                return Some(self.text(Text::Column(values)));
            }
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
        let slot = if let Some((kind, n)) = self.bindings.scalar(name) {
            self.slot(kind, n)
        } else {
            self.text(Text::Constant(self.bindings.string(name)?))
        };
        self.names.insert(name, slot);
        Some(slot)
    }

    fn expr(&mut self, expr: &'a Expr, code: &mut Vec<Step>, line: usize) -> Option<Slot> {
        use Expr::*;
        match expr {
            Var(name) => self.resolve(name),
            Str(s) => Some(self.text(Text::Constant(s))),
            Reduce(crate::syntax::Reduction::Count, _, xs)
                if matches!(self.input, Input::While) =>
            {
                let len = self.ints(xs)?.len();
                Some(self.slot(Kind::Int, i64::try_from(len).ok()?))
            }
            Index(xs, index) => {
                if let Method(handle, op, args) = xs.as_ref() {
                    if handle == "text" && op == "split" {
                        return self.split_field(args, index, code, line);
                    }
                }
                if !matches!(self.input, Input::While) {
                    return None;
                }
                let values = self.ints(xs)?;
                let index = self.expr(index, code, line)?;
                let column = self.extra.ints.len();
                self.extra.ints.push(values);
                let out = self.slot(Kind::Int, 0);
                code.push(Step::Extra(Action::Index(
                    out.index,
                    column,
                    index.index,
                    line,
                )));
                Some(out)
            }
            Method(handle, op, args) if handle == "text" => {
                if let ("trim", [value]) = (op.as_str(), args.as_slice()) {
                    let src = self.expr(value, code, line)?;
                    if src.kind != Kind::Text {
                        return None;
                    }
                    let dst = self.extra.field_slot();
                    code.push(Step::Extra(Action::Trim(dst, src.index)));
                    return Some(self.text(Text::Field(dst)));
                }
                if let ("length", [value]) = (op.as_str(), args.as_slice()) {
                    let src = self.expr(value, code, line)?;
                    if src.kind != Kind::Text {
                        return None;
                    }
                    let out = self.slot(Kind::Int, 0);
                    code.push(Step::Extra(Action::Length(out.index, src.index)));
                    return Some(out);
                }
                let [left, right] = args.as_slice() else {
                    return None;
                };
                let a = self.expr(left, code, line)?;
                let b = self.expr(right, code, line)?;
                self.test(op, a, b, code)
            }
            Binary(op, read, default) if op == "??" => self.lookup(read, default, code, line),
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
                if let Some(slot) = self.paired_contains(l, r, op == "and", code) {
                    return Some(slot);
                }
                let start = code.len();
                let a = self.expr(l, code, line)?;
                // A text test owns a fresh temporary. Use it for the joined
                // result, but never overwrite a captured or named operand.
                let dst = if matches!(code.last(), Some(Step::Test(out,_)) if *out == a.index) {
                    a
                } else {
                    let dst = self.slot(Kind::Bool, 0);
                    code.push(Step::Copy(dst.index, a.index));
                    dst
                };
                let mut right = vec![];
                let b = self.expr(r, &mut right, line)?;
                if let ([Step::Test(x, left_test)], [Step::Test(y, right_test)]) =
                    (&code[start..], right.as_slice())
                {
                    if *x == a.index
                        && *y == b.index
                        && self.extra.join_tests(*left_test, *right_test, op == "and")
                    {
                        return Some(dst);
                    }
                }
                match right.last_mut() {
                    Some(Step::Test(out, _)) if *out == b.index => *out = dst.index,
                    _ => right.push(Step::Copy(dst.index, b.index)),
                }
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
                if a.kind == Kind::Text || b.kind == Kind::Text {
                    return self.test(
                        match op {
                            Op::Eq => "==",
                            Op::Ne => "!=",
                            _ => return None,
                        },
                        a,
                        b,
                        code,
                    );
                }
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
                Statement::Let(name, None | Some(Ty::Int | Ty::Bool | Ty::String), expr) => {
                    let src = self.expr(expr, &mut code, *line)?;
                    if src.kind == Kind::Text {
                        self.names.insert(name, src);
                        continue;
                    }
                    let dst = self.slot(src.kind, 0);
                    self.names.insert(name, dst);
                    code.push(Step::Copy(dst.index, src.index));
                }
                Statement::Set(name, expr) => {
                    let dst = self.resolve(name)?;
                    let src = self.expr(expr, &mut code, *line)?;
                    if src.kind != dst.kind || src.kind == Kind::Text {
                        return None;
                    }
                    if self.bindings.scalar(name).is_some() {
                        self.changed.insert(name, dst);
                    }
                    code.push(Step::Copy(dst.index, src.index));
                }
                Statement::Put(name, key, value) => {
                    if matches!(self.input, Input::While) {
                        return None;
                    }
                    let map = self.map(name)?;
                    let key = self.expr(key, &mut code, *line)?;
                    let start = code.len();
                    let value = self.expr(value, &mut code, *line)?;
                    if key.kind != Kind::Text || value.kind != Kind::Int {
                        return None;
                    }
                    if let Some(update) =
                        self.increment(&code[start..], map, key.index, value.index)
                    {
                        code.truncate(start);
                        code.push(Step::Extra(update));
                    } else {
                        code.push(Step::Extra(Action::Store(map, key.index, value.index)));
                    }
                }
                Statement::Push(name, value) => {
                    if matches!(self.input, Input::While) {
                        return None;
                    }
                    let src = self.expr(value, &mut code, *line)?;
                    self.append(name, src, &mut code)?;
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

    fn scalar_writes(&self, env: &crate::runtime::Frame, writes: &mut Vec<(usize, Data)>) {
        for (name, slot) in &self.changed {
            let n = self.slots[slot.index];
            let value = match slot.kind {
                Kind::Text => unreachable!("immutable text operands"),
                Kind::Bool => Data::Bool(n != 0),
                Kind::Int => Data::Int(n),
            };
            writes.push((env.index(name), value));
        }
    }

    // For "if condition { total += delta }" with an invariant delta, all
    // intermediate totals lie between the starting value and the all-hit
    // endpoint. If either limit might fail, keep the checked row order.
    fn count_guard(&mut self, code: &[Step], remaining: &mut usize) -> bool {
        let n = self.input.len();
        if n > *remaining {
            return false;
        }
        let Some((Step::Branch(condition, yes, no, Some(_)), guard)) = code.split_last() else {
            return false;
        };
        let [Step::Binary(sum, Op::Add, left, right, _), Step::Copy(dst, src)] = yes.as_slice()
        else {
            return false;
        };
        if !no.is_empty() || dst != left || src != sum || dst == right {
            return false;
        }
        let start = i128::from(self.slots[*dst]);
        let delta = i128::from(self.slots[*right]);
        let total = |hits: usize| i64::try_from(start + delta * hits as i128);
        if total(n).is_err() {
            return false;
        }
        let hits = match (guard, self.columns.as_slice()) {
            ([], [(_, slot, Source::Bools(values))])
                if slot.index == *condition && values.len() == n =>
            {
                values.iter().filter(|&&v| v != 0).count()
            }
            ([Step::Test(out, test)], []) if out == condition => self.extra.count_matches(*test, n),
            _ => return false,
        };
        let Ok(value) = total(hits) else { return false };
        self.slots[*dst] = value;
        *remaining -= n;
        true
    }

    fn run_text_guard(&mut self, code: &[Step], remaining: &mut usize) -> Result<bool> {
        let [Step::Test(out, test), Step::Branch(condition, yes, no, line)] = code else {
            return Ok(false);
        };
        if !self.columns.is_empty() || out != condition || !no.is_empty() {
            return Ok(false);
        }
        match (line, yes.as_slice()) {
            (_, [Step::Extra(Action::Append(out, _))]) => {
                let n = self.input.len();
                let charged = n.min(*remaining);
                if !self.extra.select_lines(*out, *test, charged) {
                    return Ok(false);
                }
                *remaining -= charged;
                anyhow::ensure!(charged == n, "task iteration budget exhausted");
            }
            (None, [Step::Extra(Action::Count)]) => {
                // The guard is a single infallible text predicate.
                let n = self.input.len();
                let charged = n.min(*remaining);
                *remaining -= charged;
                self.extra.count = self.extra.count_matches(*test, charged) as i64;
                anyhow::ensure!(charged == n, "task iteration budget exhausted");
            }
            (Some(branch), [Step::Binary(sum, Op::Add, left, right, at), Step::Copy(dst, src)])
                if sum == src && dst == left =>
            {
                // Preserve order when both operands name the accumulator,
                // or when overflow precedes budget exhaustion.
                for i in 0..self.input.len() {
                    *remaining = remaining
                        .checked_sub(1)
                        .context("task iteration budget exhausted")?;
                    if self.extra.matches(*test, i) {
                        self.slots[*dst] = self.slots[*left]
                            .checked_add(self.slots[*right])
                            .with_context(|| message(*at, "integer overflow or division by zero"))
                            .with_context(|| format!("line {branch}"))?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn run(&mut self, code: &[Step], remaining: &mut usize) -> Result<()> {
        if self.count_guard(code, remaining) || self.run_text_guard(code, remaining)? {
            return Ok(());
        }
        // A leading text test depends only on the row and borrowed captures.
        // Resolve the instruction once, outside the dispatch loop. The
        // remaining instructions may still use the result in any expression.
        let (test, code) = match code {
            [Step::Test(out, test), rest @ ..] => (Some((*out, *test)), rest),
            _ => (None, code),
        };
        for i in 0..self.input.len() {
            *remaining = remaining
                .checked_sub(1)
                .context("task iteration budget exhausted")?;
            for &(_, slot, source) in &self.columns {
                self.slots[slot.index] = source.load(i);
            }
            if let Some((out, test)) = test {
                self.slots[out] = i64::from(self.extra.matches(test, i));
            }
            execute(code, &mut self.slots, &mut self.extra, i)?;
        }
        Ok(())
    }
}

fn message(line: usize, error: &str) -> String {
    if line == 0 {
        error.into()
    } else {
        format!("line {line}: {error}")
    }
}

fn execute(code: &[Step], slots: &mut [i64], extra: &mut text::State, i: usize) -> Result<()> {
    for step in code {
        match *step {
            Step::Test(out, test) => slots[out] = i64::from(extra.matches(test, i)),
            Step::Extra(ref action) => extra.execute(action, slots, i)?,
            Step::Copy(to, from) => slots[to] = slots[from],
            Step::Neg(to, x, line) => {
                slots[to] = slots[x]
                    .checked_neg()
                    .with_context(|| message(line, "integer overflow"))?;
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
                .with_context(|| message(line, "integer overflow or division by zero"))?;
            }
            Step::Branch(test, ref yes, ref no, line) => {
                let branch = if slots[test] != 0 { yes } else { no };
                if branch.is_empty() {
                    continue;
                }
                let result = execute(branch, slots, extra, i);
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
    let input = match &schema {
        Data::Val(_) => Input::Lines(Text::Lines(&[]), 0),
        Data::Packed(column) => Input::Packed(column),
        Data::Table(table) => Input::Table(table),
        _ => return push::plan(item, body, &schema).map(|_| "specialized"),
    };
    let mut plan = Plan::new(item, input, Bindings::Types(names), 0);
    if plan.block(body).is_some() {
        if plan.extended() {
            return Some("specialized");
        }
        if native::supported(&plan) {
            return Some("adaptive");
        }
    }
    push::plan(item, body, &schema).map(|_| "specialized")
}

pub fn try_run(
    item: &str,
    data: &Data,
    body: &[Stmt],
    env: &mut crate::runtime::Frame<'_>,
    remaining: &mut usize,
    engine: &mut Option<crate::jit::Engine>,
) -> Option<Result<()>> {
    // Keep the column-copy kernel for pure selections of packed data.
    if !matches!(data, Data::Val(_) | Data::Tagged(..) | Data::Selected(..)) {
        if let Some(plan) = push::plan(item, body, data) {
            return plan.run(data, env, remaining);
        }
    }
    let mut plan = Plan::new(
        item,
        Input::prepare(data)?,
        Bindings::Values(env),
        *remaining,
    );
    let Some(code) = plan.block(body) else {
        drop(plan);
        return push::plan(item, body, data)?.run(data, env, remaining);
    };
    // The fast integer map stores only counts. Use the checked evaluator
    // when it also needs to preserve the origin of dynamic source keys.
    if !plan.extra.maps.is_empty() && data.trace() != crate::privacy::Trace::Plain {
        return None;
    }
    if !plan.valid() {
        return None;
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
    // Borrowed operands must be dropped before writing back any binding.
    let mut writes =
        Vec::with_capacity(plan.changed.len() + plan.extra.maps.len() + plan.extra.arrays.len());
    plan.scalar_writes(env, &mut writes);
    for (name, map) in plan.extra.maps.drain(..) {
        writes.push((env.index(name), Data::Val(map)));
    }
    for (name, array) in plan.extra.arrays.drain(..) {
        writes.push((env.index(name), array.finish(data)));
    }
    drop(plan);
    for (index, value) in writes {
        env.store(index, value);
    }
    Some(Ok(()))
}

// A collection is a guarded projection. Even for count(), evaluate the
// projection so that arithmetic errors are reported at the original row.
pub(crate) fn collect(
    data: &Data,
    body: &Expr,
    name: &str,
    guard: Option<&Expr>,
    count: bool,
    env: &crate::runtime::Frame,
    remaining: &mut usize,
) -> Option<Result<Data>> {
    let mut plan = Plan::new(
        name,
        Input::prepare(data)?,
        Bindings::Values(env),
        *remaining,
    );
    let mut code = Vec::new();
    let mut project = Vec::new();
    let identity_row =
        matches!(body,Expr::Var(n) if n.as_str()==name) && matches!(data, Data::Table(_));
    if !count || !identity_row {
        let val = plan.expr(body, &mut project, 0)?;
        if !count {
            plan.append("", val, &mut project)?;
        }
    }
    if count {
        project.push(Step::Extra(Action::Count));
    }
    if let Some(test) = guard {
        let ok = plan.expr(test, &mut code, 0)?;
        code.push(Step::Branch(ok.index, project, vec![], None));
    } else {
        code = project;
    }
    if !plan.valid() {
        return None;
    }
    Some(plan.run(&code, remaining).map(|()| {
        if count {
            Data::Int(plan.extra.count)
        } else {
            plan.extra.arrays.pop().unwrap().1.finish(data)
        }
    }))
}
