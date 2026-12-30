use crate::privacy;
use crate::privacy::Trace;
use crate::rows::{Column, Rows, SelectedLines};
use crate::syntax::Reduction;
use crate::{
    adapters, check,
    jit::Engine,
    syntax::{Expr, Item, Program, Statement, Stmt, Ty},
    system, toolkit,
};
use anyhow::{bail, ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, rc::Rc};

#[derive(Default)]
pub struct Grants {
    pub output_paths: Option<std::collections::BTreeSet<String>>,
    pub pinned: Option<BTreeMap<String, String>>,
    pub audit: Option<crate::control::Audit>,
    pub budget: Option<crate::control::workflow::Budget>,
    pub answer_only: bool,
    pub max_steps: usize,
    pub calls_left: usize,
    pub wait_ms: u64,
    pub git: crate::git::Git,
    pub mcp: Option<crate::mcp::Binding>,
    pub tool: crate::process::Tool,
    pub store: Option<crate::retained::Store>,
    pub project: Option<crate::project::Project>,
    pub proposal: Option<String>,
    pub test_inputs: crate::git::Inputs,
    pub root: Option<Dir>,
    pub output: Option<Dir>,
    pub disk: String,
    pub sensor: Option<String>,
    pub job: String,
    pub crontab: String,
    pub approved: String,
    pub ssh: String,
    pub ssh_config: Option<String>,
    pub alias: String,
}

#[derive(Clone)]
pub enum Data {
    // Scalars live in the frame itself, so evaluating one never allocates.
    Float(f64),
    Int(i64),
    Bool(bool),
    // Text borrowed from the array or the column that holds it.
    Line(Rc<Value>, usize, Trace),
    Cell(Rc<Rows>, u32, usize),
    Array(Rc<Vec<f64>>),
    Val(Rc<Value>),
    Tagged(Rc<Value>, Trace),
    Hits(Rc<toolkit::Search>),
    // Keep search metadata live until a result is rendered. A projected
    // search must still reject incomplete counts and iteration.
    Fields(Rc<BTreeMap<String, Data>>),
    Packed(Rc<Column>),
    Selected(Rc<SelectedLines>, Trace),
    Table(Rc<Rows>),
    Row(Rc<Rows>, usize),
}
impl From<Value> for Data {
    fn from(v: Value) -> Self {
        match v {
            Value::Bool(b) => Self::Bool(b),
            Value::Number(ref n) => match n.as_i64() {
                Some(n) => Self::Int(n),
                None => Self::Val(Rc::new(v)),
            },
            v => Self::Val(Rc::new(v)),
        }
    }
}
impl Data {
    fn tagged(v: Value, trace: Trace) -> Self {
        if trace == Trace::Plain || v.is_boolean() || v.is_null() {
            v.into()
        } else {
            Self::Tagged(Rc::new(v), trace)
        }
    }
    pub(crate) fn trace(&self) -> Trace {
        match self {
            Self::Tagged(_, t) | Self::Line(_, _, t) | Self::Selected(_, t) => t.clone(),
            _ => Trace::Plain,
        }
    }
    fn list(values: impl IntoIterator<Item = Result<Data>>) -> Result<Self> {
        let mut rows = Vec::new();
        let mut trace = Trace::Plain;
        for value in values {
            let value = value?;
            trace.push(rows.len(), value.trace());
            rows.push(value.value());
        }
        Ok(Self::tagged(Value::Array(rows), trace))
    }
    fn val(&self) -> &Value {
        match self {
            Self::Val(v) | Self::Tagged(v, _) => v,
            Self::Selected(lines, _) => lines.as_value(),
            _ => unreachable!(),
        }
    }
    fn text(&self) -> &str {
        self.str().unwrap()
    }
    pub(crate) fn str(&self) -> Option<&str> {
        match self {
            Self::Val(v) | Self::Tagged(v, _) => v.as_str(),
            Self::Line(items, i, _) => items[*i].as_str(),
            Self::Cell(rows, col, i) => match rows.data(*col as usize) {
                Column::Text(xs) => Some(&xs[*i]),
                _ => None,
            },
            _ => None,
        }
    }
    fn truth(&self) -> bool {
        let Self::Bool(b) = self else { unreachable!() };
        *b
    }
    fn int(&self) -> i64 {
        match self {
            Self::Int(n) => *n,
            Self::Tagged(v, _) => v.as_i64().unwrap(),
            _ => unreachable!(),
        }
    }
    pub(crate) fn float(&self) -> f64 {
        match self {
            Self::Float(f) => *f,
            Self::Int(n) => *n as f64,
            _ => self.val().as_f64().unwrap(),
        }
    }
    fn is_null(&self) -> bool {
        matches!(self, Self::Val(v) if v.is_null())
    }
    fn map_key(self) -> String {
        match self.value() {
            Value::String(key) => key,
            Value::Number(n) => n.to_string(),
            _ => unreachable!("checked map key"),
        }
    }
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Packed(xs) => xs.len(),
            Self::Selected(lines, _) => lines.len(),
            Self::Table(rows) => rows.len(),
            Self::Array(a) => a.len(),
            Self::Val(v) | Self::Tagged(v, _) if v.is_object() => v.as_object().unwrap().len(),
            Self::Val(v) | Self::Tagged(v, _) => v.as_array().unwrap().len(),
            _ => unreachable!(),
        }
    }
    fn at(&self, i: usize) -> Result<Self> {
        ensure!(i < self.len(), "index {i} out of bounds");
        Ok(match self {
            Self::Packed(xs) => xs.get(i).into(),
            Self::Selected(lines, t) => Self::tagged(lines.get(i).clone(), t.index(i).clone()),
            Self::Table(rows) => Self::Row(rows.clone(), i),
            Self::Array(a) => Self::Float(a[i]),
            Self::Val(v) if v[i].is_string() => Self::Line(v.clone(), i, Trace::Plain),
            Self::Tagged(v, t) if v[i].is_string() => Self::Line(v.clone(), i, t.index(i).clone()),
            Self::Tagged(v, t) => Self::tagged(v[i].clone(), t.index(i).clone()),
            _ => self.val()[i].clone().into(),
        })
    }
    fn value(self) -> Value {
        match self {
            Self::Val(v) | Self::Tagged(v, _) => Rc::unwrap_or_clone(v),
            Self::Selected(lines, _) => lines.prefix(lines.len()),
            Self::Array(a) => json!(*a),
            Self::Float(f) => json!(f),
            Self::Int(n) => n.into(),
            Self::Bool(b) => b.into(),
            Self::Line(..) | Self::Cell(..) => self.text().into(),
            Self::Packed(xs) => Value::Array((0..xs.len()).map(|i| xs.get(i)).collect()),
            Self::Table(rows) => Value::Array((0..rows.len()).map(|i| rows.object(i)).collect()),
            Self::Row(rows, i) => rows.object(i),
            Self::Hits(_) | Self::Fields(_) => unreachable!("search values require a preview"),
        }
    }
    fn preview(self, compact: bool) -> Result<Value> {
        if let Self::Fields(fields) = self {
            let mut obj = json!({});
            for (name, field) in Rc::unwrap_or_clone(fields) {
                obj[name] = field.preview(compact)?;
            }
            return Ok(obj);
        }
        if let Self::Hits(s) = self {
            let mut rows = s.rows.clone();
            for row in &rows {
                hit_trace(row).value(row)?;
            }
            let report = |hits: Value, count: usize| {
                let mut result = json!({"total":s.total,"truncated":s.total>count as u64,"hits":hits,"binarySkipped":s.binary});
                if s.redactions > 0 {
                    result["redactions"] = json!(s.redactions);
                }
                if s.protected > 0 {
                    result["sensitiveSkipped"] = json!(s.protected);
                }
                if s.invalid_utf8 > 0 {
                    result["invalidUtf8Skipped"] = json!(s.invalid_utf8);
                }
                result
            };
            if compact {
                if let Some(hits) = crate::view::compact(&rows, 3800) {
                    return Ok(report(hits, rows.len()));
                }
            }
            trim(&mut rows)?;
            let len = rows.len();
            return Ok(report(Value::Array(rows), len));
        }
        let trace = self.trace();
        let v = self.value();
        trace.value(&v)?;
        Ok(v)
    }
    fn output(self, compact: bool, ty: &Ty, records: &crate::syntax::Records) -> Result<Value> {
        let mut value = self.preview(compact)?;
        // Each leaf was checked with its own origin before layout. Check
        // the assembled structure for sensitive field names and pairs too.
        Trace::Source.value(&value)?;
        if (matches!(
            ty,
            Ty::Record(_) | Ty::Output(_) | Ty::Optional(_) | Ty::List(_) | Ty::Map(..)
        )) && !crate::json::fits(&value, 4096)
        {
            omit_streams(&mut value, ty, records);
            if ty.contains_search() {
                while !crate::json::fits(&value, 4096) && shorten_previews(&mut value, ty) {}
            }
        }
        if let Value::Array(rows) = &mut value {
            let total = rows.len();
            if compact && total <= 1024 {
                if let Some(table) = crate::view::compact(rows, 4096) {
                    return Ok(table);
                }
            }
            if total > 1024 || !crate::json::fits(rows, 4096) {
                rows.truncate(20);
                if compact {
                    if let Some(items) = crate::view::compact(rows, 3800) {
                        return Ok(json!({"total":total,"truncated":true,"items":items}));
                    }
                }
                trim(rows)?;
                return Ok(json!({"total":total,"truncated":true,"items":rows}));
            }
        }
        Ok(value)
    }
}

// Trim all nested previews evenly. Never truncate an unrelated array or
// discard totals, exclusion counts or sibling values to fit the answer.
fn shorten_previews(value: &mut Value, ty: &Ty) -> bool {
    match ty {
        Ty::Hits => {
            let Some(hits) = value.get_mut("hits") else {
                return false;
            };
            if let Some(rows) = hits.as_array_mut() {
                if rows.pop().is_none() {
                    return false;
                }
            } else if let Some(rows) = hits.get_mut("rows").and_then(Value::as_array_mut) {
                if rows.pop().is_none() {
                    return false;
                }
            } else if let Some(groups) = hits.get_mut("groups").and_then(Value::as_array_mut) {
                let Some(group) = groups.last_mut() else {
                    return false;
                };
                let rows = group["rows"].as_array_mut().unwrap();
                rows.pop();
                if rows.is_empty() {
                    groups.pop();
                }
            } else {
                return false;
            }
            value["truncated"] = json!(true);
            true
        }
        Ty::Optional(inner) if !value.is_null() => shorten_previews(value, inner),
        Ty::Output(fields) => {
            let mut changed = false;
            for (k, t) in fields {
                if let Some(v) = value.get_mut(k) {
                    changed |= shorten_previews(v, t);
                }
            }
            changed
        }
        _ => false,
    }
}
// Render only typed Run values. A user object with fields named stdout
// and stderr must never be silently rewritten. Projection happens earlier.
fn omit_streams(value: &mut Value, ty: &Ty, records: &crate::syntax::Records) {
    if value.is_null() {
        return;
    }
    match ty {
        Ty::Record(n) if n == "Run" => {
            if let Some(obj) = value.as_object_mut() {
                for stream in ["stdout", "stderr"] {
                    if let Some(Value::String(s)) = obj.remove(stream) {
                        obj.insert(format!("{stream}OmittedBytes"), json!(s.len()));
                    }
                }
            }
        }
        Ty::Optional(t) => omit_streams(value, t, records),
        Ty::Map(_, t) => {
            if let Some(map) = value.as_object_mut() {
                for v in map.values_mut() {
                    omit_streams(v, t, records);
                }
            }
        }
        Ty::List(t) => {
            if let Some(items) = value.as_array_mut() {
                for item in items {
                    omit_streams(item, t, records);
                }
            }
        }
        Ty::Output(fields) => {
            for (key, t) in fields {
                if let Some(v) = value.get_mut(key) {
                    omit_streams(v, t, records);
                }
            }
        }
        Ty::Record(n) => {
            if let Some(fields) = records.get(n) {
                for (key, (t, _)) in fields {
                    if let Some(v) = value.get_mut(key) {
                        omit_streams(v, t, records);
                    }
                }
            } else if let Some(fields) = value["kind"]
                .as_str()
                .and_then(|tag| records.variants.get(n)?.get(tag))
            {
                for (key, t) in fields {
                    if let Some(v) = value.get_mut(key) {
                        omit_streams(v, t, records);
                    }
                }
            }
        }
        _ => (),
    }
}

fn compare_keys(a: &Value, b: &Value) -> std::cmp::Ordering {
    if let (Some(left), Some(right)) = (a.as_str(), b.as_str()) {
        left.cmp(right)
    } else if let (Some(left), Some(right)) = (a.as_i64(), b.as_i64()) {
        left.cmp(&right)
    } else {
        a.as_f64()
            .unwrap()
            .partial_cmp(&b.as_f64().unwrap())
            .expect("finite sort keys")
    }
}

fn numeric_reduce(value: Data, kind: Reduction, integer: bool) -> Result<Data> {
    if integer {
        fn reduce(mut values: impl Iterator<Item = i64>, kind: Reduction) -> Result<Data> {
            let n = match kind {
                Reduction::Sum => Some(
                    values
                        .try_fold(0i64, i64::checked_add)
                        .context("integer overflow in sum")?,
                ),
                Reduction::Min => values.min(),
                Reduction::Max => values.max(),
                Reduction::Count => unreachable!(),
            };
            Ok(n.map_or_else(|| Value::Null.into(), Data::Int))
        }
        if let Data::Packed(xs) = &value {
            let Column::Int(nums) = xs.as_ref() else {
                bail!("expected integer array")
            };
            return reduce(nums.iter().copied(), kind);
        }
        let values = value.val().as_array().context("expected integer array")?;
        return reduce(values.iter().map(|v| v.as_i64().unwrap()), kind);
    }
    fn reduce(mut iter: impl Iterator<Item = f64>, kind: Reduction) -> Result<Data> {
        let n = match kind {
            Reduction::Sum => Some(iter.try_fold(0.0, |a, b| {
                let n = a + b;
                ensure!(n.is_finite(), "non-finite sum");
                Ok::<_, anyhow::Error>(n)
            })?),
            Reduction::Min => iter.reduce(f64::min),
            Reduction::Max => iter.reduce(f64::max),
            Reduction::Count => unreachable!(),
        };
        Ok(n.map_or_else(|| Value::Null.into(), Data::Float))
    }
    match value {
        Data::Array(values) => reduce(values.iter().copied(), kind),
        _ => reduce(
            value
                .val()
                .as_array()
                .context("expected float64 array")?
                .iter()
                .map(|v| v.as_f64().unwrap()),
            kind,
        ),
    }
}

fn trim(rows: &mut Vec<Value>) -> Result<()> {
    while !rows.is_empty() && !crate::json::fits(rows, 3800) {
        rows.pop();
    }
    Ok(())
}
fn typed(program: &Program, ty: &Ty, mut v: Value, path: &str) -> Result<Data> {
    if ty == &Ty::Array {
        return Ok(Data::Array(Rc::new(
            serde_json::from_value(v).with_context(|| format!("{path}: expected float64[]"))?,
        )));
    }
    if let Ty::List(inner) = ty {
        if matches!(inner.as_ref(), Ty::Int | Ty::Bool) {
            let Value::Array(xs) = v else {
                bail!("{path}: expected {}", ty.name())
            };
            let mut column = Column::new(inner, xs.len()).context("invalid primitive array")?;
            for (i, v) in xs.into_iter().enumerate() {
                column
                    .push(v)
                    .with_context(|| format!("{path}[{i}]: expected {}", inner.name()))?;
            }
            return Ok(Data::Packed(Rc::new(column)));
        }
    }
    check::validate(&program.records, ty, &mut v, path)?;
    if let Ty::List(inner) = ty {
        // Incomplete Run values have an alternate layout with no streams.
        if let Ty::Record(name) = inner.as_ref() {
            if name != "Run" {
                if let (Some(fields), Some(values)) = (program.records.get(name), v.as_array_mut())
                {
                    // Defaults can complete a sensitive name/value pair.
                    if fields.values().any(|(_, default)| default.is_some()) {
                        for row in values.iter() {
                            privacy::value(row)?;
                        }
                    }
                    if let Some(rows) = Rows::from_validated(fields, values) {
                        return Ok(Data::Table(Rc::new(rows)));
                    }
                }
            }
        }
    }
    Ok(v.into())
}

mod arguments;

pub fn arguments(program: &Program, item: &Item, args: &str) -> Result<Vec<Data>> {
    if let Some(values) = arguments::columns(program, item, args) {
        return Ok(values);
    }
    let input = crate::json::parse(args.as_bytes())?;
    privacy::value(&input)?;
    let Value::Object(mut fields) = input else {
        bail!("task arguments must be a JSON object")
    };
    let mut inputs = vec![];
    for (name, ty) in &item.params {
        let value = fields
            .remove(name)
            .or_else(|| item.defaults.get(name).cloned())
            .with_context(|| format!("missing argument '{name}'"))?;
        inputs.push(typed(program, ty, value, name)?);
    }
    if let Some(name) = fields.keys().next() {
        bail!("unknown argument '{name}'")
    }
    Ok(inputs)
}

const MAX_TEXT: usize = 16 * 1024 * 1024;
fn append(text: &mut String, piece: &str) -> Result<()> {
    ensure!(
        piece.len() <= MAX_TEXT - text.len(),
        "generated string exceeds 16 MiB"
    );
    text.push_str(piece);
    Ok(())
}
fn owned(value: Option<Value>) -> String {
    let Some(Value::String(text)) = value else {
        unreachable!("checked text argument")
    };
    text
}

fn join<'a>(values: impl IntoIterator<Item = &'a str>, separator: &str) -> Result<Value> {
    let mut text = String::new();
    for (index, piece) in values.into_iter().enumerate() {
        if index > 0 {
            append(&mut text, separator)?;
        }
        append(&mut text, piece)?;
    }
    Ok(Value::String(text))
}
pub(crate) const MAX_FIELDS: usize = 1_000_000;
fn parts<'a>(items: impl Iterator<Item = &'a str>) -> Result<Value> {
    let mut values = Vec::new();
    for s in items {
        ensure!(
            values.len() < MAX_FIELDS,
            "split exceeds {MAX_FIELDS} fields"
        );
        values.push(Value::String(s.to_owned()));
    }
    Ok(Value::Array(values))
}

fn text_test(op: &str) -> Option<fn(&str, &str) -> bool> {
    Some(match op {
        "contains" => |a, b| a.contains(b),
        "startsWith" => |a, b| a.starts_with(b),
        "endsWith" => |a, b| a.ends_with(b),
        _ => return None,
    })
}

fn equal(a: Data, b: Data) -> bool {
    match (&a, &b) {
        (Data::Int(a), Data::Int(b)) => a == b,
        (Data::Bool(a), Data::Bool(b)) => a == b,
        _ => match (a.str(), b.str()) {
            (Some(a), Some(b)) => a == b,
            _ => a.value() == b.value(),
        },
    }
}

fn binary(op: &str, a: Data, b: Data) -> Result<Data> {
    macro_rules! compare {
        ($a:expr,$b:expr) => {
            match op {
                "<" => Data::Bool($a < $b),
                ">" => Data::Bool($a > $b),
                "<=" => Data::Bool($a <= $b),
                ">=" => Data::Bool($a >= $b),
                _ => unreachable!(),
            }
        };
    }
    Ok(match op {
        "==" => Data::Bool(equal(a, b)),
        "!=" => Data::Bool(!equal(a, b)),
        "and" | "or" => b,
        "+" if a.str().is_some() => Data::tagged(
            join([a.text(), b.text()], "")?,
            Trace::combine([a.trace(), b.trace()]),
        ),
        _ if matches!(a, Data::Int(_)) || matches!(&a, Data::Tagged(v,_) if v.is_i64()) => {
            let (x, y) = (a.int(), b.int());
            let z = match op {
                "+" => x.checked_add(y),
                "-" => x.checked_sub(y),
                "*" => x.checked_mul(y),
                "/" => x.checked_div(y),
                _ => return Ok(compare!(x, y)),
            }
            .context("integer overflow or division by zero")?;
            Data::Int(z)
        }
        _ => {
            let (x, y) = (a.float(), b.float());
            let z = match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                _ => return Ok(compare!(x, y)),
            };
            ensure!(z.is_finite(), "non-finite float64");
            Data::Float(z)
        }
    })
}

#[derive(Debug)]
struct Recoverable {
    code: &'static str,
    message: String,
    explicit: bool,
}
pub(crate) fn explicit_throw(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Recoverable>()
        .is_some_and(|e| e.explicit)
}
impl std::fmt::Display for Recoverable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Recoverable {}
fn recoverable(code: &'static str, error: anyhow::Error) -> anyhow::Error {
    if error.is::<crate::limits::LaunchLimit>() {
        return error;
    }
    if error.is::<privacy::Blocked>() {
        return error;
    }
    if privacy::sensitive(&format!("{error:#}")) {
        return privacy::Blocked::new("sensitiveData").into();
    }
    Recoverable {
        code,
        message: format!("{error:#}"),
        explicit: false,
    }
    .into()
}
enum Flow {
    Return(Data),
    Next,
    Break,
    Continue,
}
fn complete(h: &toolkit::Search) -> Result<()> {
    if !h.incomplete() {
        return Ok(());
    }
    let skipped = h.examples();
    let files = if skipped.is_empty() {
        String::new()
    } else {
        format!(" Skipped files include {}.", skipped.join(", "))
    };
    bail!("incomplete search (sensitiveSkipped={}, binarySkipped={}, invalidUtf8Skipped={}, redactions={}).{files} Narrow inFiles, or return the search result directly for partial matches",
        h.protected, h.binary, h.invalid_utf8, h.redactions)
}
fn hit_trace(row: &Value) -> Trace {
    Trace::path(row["path"].as_str().unwrap())
}
fn visited(data: Data) -> Result<Data> {
    let Data::Hits(h) = &data else {
        return Ok(data);
    };
    complete(h)?;
    let rows = h.matches()?;
    let trace = Trace::items(rows.as_array().unwrap().iter().map(hit_trace).collect());
    Ok(if trace == Trace::Plain {
        Data::Val(rows)
    } else {
        Data::Tagged(rows, trace)
    })
}
// Every call owns its values. The name index is shared with the checked
// program and needed only for setup and planning, not local reads or writes.
pub(crate) struct Frame<'a> {
    names: &'a BTreeMap<String, usize>,
    values: Vec<Option<Data>>,
}
impl<'a> Frame<'a> {
    fn new(item: &'a Item) -> Self {
        let names = item.slots.get().expect("checked function");
        Self {
            names,
            values: vec![None; names.len()],
        }
    }
    pub(crate) fn get(&self, name: &str) -> Option<&Data> {
        self.values[*self.names.get(name)?].as_ref()
    }
    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut Data> {
        self.values[*self.names.get(name)?].as_mut()
    }
    pub(crate) fn index(&self, name: &str) -> usize {
        self.names[name]
    }
    pub(crate) fn store(&mut self, index: usize, value: Data) {
        self.values[index] = Some(value);
    }
    fn insert(&mut self, name: &str, value: Data) {
        self.values[self.names[name]] = Some(value);
    }
    fn remove(&mut self, name: &str) {
        self.values[self.names[name]] = None;
    }
}

struct Host<'a> {
    program: &'a Program,
    contract: &'a check::Contract,
    entry: &'a Item,
    depth: usize,
    grants: Grants,
    env: Frame<'a>,
    jit: Option<Engine>,
    preview: bool,
    remaining: usize,
    wait_deadline: Option<std::time::Instant>,
}
impl<'a> Host<'a> {
    fn charge_call(&mut self) -> Result<()> {
        crate::limits::checkpoint();
        self.grants.calls_left = self
            .grants
            .calls_left
            .checked_sub(1)
            .context("toolkit call budget exhausted")?;
        Ok(())
    }
    fn tick(&mut self) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .context("task iteration budget exhausted")?;
        crate::limits::iteration(self.remaining);
        Ok(())
    }
    fn call(&mut self, f: &Item, mut inputs: Vec<Data>) -> Result<Data> {
        for ((_, ty), v) in f.params.iter().zip(&mut inputs) {
            match ty {
                Ty::Float => *v = Data::Float(v.float()),
                Ty::Array if !matches!(v, Data::Array(_)) => {
                    *v = Data::Array(Rc::new(serde_json::from_value(v.val().clone())?))
                }
                _ => (),
            }
        }
        if self.jit.is_none() {
            self.jit = Some(Engine::new()?);
        }
        Ok(Data::Float(self.jit.as_mut().unwrap().call(
            f,
            &inputs,
            &mut self.remaining,
        )?))
    }
    fn invoke(&mut self, name: &str, args: &crate::syntax::Arguments) -> Result<Data> {
        let native = self.contract.kernels.contains(name);
        if !native {
            self.tick()?;
        }
        ensure!(self.depth < 32, "function nesting exceeds 32");
        if let Some((_, fields)) = self.program.records.constructor(name) {
            let mut obj = json!({"kind":name});
            for ((_, arg), index) in args.iter().zip(crate::syntax::positions(args, fields)?) {
                obj[&fields[index].0] = self.eval(arg)?.value();
            }
            return Ok(obj.into());
        }
        let f = self
            .program
            .items
            .iter()
            .find(|item| item.name == name)
            .context("unknown function")?;
        let mut values = vec![None; f.params.len()];
        for ((_, arg), index) in args.iter().zip(crate::syntax::positions(args, &f.params)?) {
            if !f.needs.contains_key(&f.params[index].0) {
                values[index] = Some(self.eval(arg)?);
            }
        }
        let mut inputs = vec![];
        for ((param, ty), value) in f.params.iter().zip(values) {
            if f.needs.contains_key(param) {
                continue;
            }
            let v = match value {
                Some(v) => v,
                None => typed(
                    self.program,
                    ty,
                    f.defaults
                        .get(param)
                        .context("missing function argument")?
                        .clone(),
                    param,
                )?,
            };
            inputs.push(if *ty == Ty::Float {
                Data::Float(v.float())
            } else {
                v
            });
        }
        if native {
            let before = self.remaining;
            let value = self.call(f, inputs)?;
            if self.remaining == before {
                self.tick()?;
            }
            return Ok(value);
        }
        let saved = std::mem::replace(&mut self.env, Frame::new(f));
        let caller = std::mem::replace(&mut self.entry, f);
        self.depth += 1;
        let result = self.interpret(f, inputs);
        self.depth -= 1;
        self.entry = caller;
        self.env = saved;
        result.with_context(|| format!("in {name}"))
    }
    fn interpret(&mut self, f: &Item, inputs: Vec<Data>) -> Result<Data> {
        for ((name, _), value) in f
            .params
            .iter()
            .filter(|(name, _)| !f.needs.contains_key(name))
            .zip(inputs)
        {
            self.env.insert(name, value);
        }
        for (line, s) in &f.body {
            if let Flow::Return(value) =
                self.statement(s).with_context(|| format!("line {line}"))?
            {
                return Ok(value);
            }
        }
        self.eval(&f.result)
            .with_context(|| format!("line {}", f.line))
    }
    fn method(&mut self, name: &str, op: &str, args: Vec<Data>) -> Result<Data> {
        if name == "text" {
            let value = || args[0].text();
            let param = || args[1].text();
            let result = match op {
                "lines" => parts(value().lines())?,
                "words" => parts(value().split_whitespace())?,
                "matchLines" => {
                    let regex = toolkit::line_regex(param())?;
                    parts(value().lines().filter(|line| regex.is_match(line)))?
                }
                "split" => parts(value().split(param()))?,
                "join" => join(
                    args[0]
                        .val()
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap()),
                    param(),
                )?,
                "trim" => json!(value().trim()),
                "replace" => join(value().split(param()), args[2].text())?,
                _ => unreachable!(),
            };
            let trace = match op {
                "join" => {
                    let xs = args[0].trace();
                    let n = args[0].len();
                    Trace::combine(
                        (0..n)
                            .map(|i| xs.index(i).clone())
                            .chain((n > 1).then(|| args[1].trace())),
                    )
                }
                "replace" => Trace::combine(args.iter().map(Data::trace)),
                _ => args[0].trace(),
            };
            return Ok(Data::tagged(result, trace));
        }
        if name == "json" {
            let mut args = args.into_iter();
            let first = args.next().unwrap();
            return match op {
                "encode" => Ok(first),
                "stringify" => {
                    Ok(Value::String(crate::json::bounded(&first.value(), MAX_TEXT)?).into())
                }
                "at" => {
                    let mut value = first.value();
                    for key in args.next().unwrap().val().as_array().unwrap() {
                        let key = key.as_str().unwrap();
                        value = value
                            .get_mut(key)
                            .with_context(|| format!("missing JSON key '{key}'"))?
                            .take();
                    }
                    Ok(value.into())
                }
                _ => unreachable!(),
            };
        }
        let g = &self.grants;
        let root = || g.root.as_ref().unwrap();
        let output = |path: &str| -> Result<&Dir> {
            ensure!(
                g.output_paths
                    .as_ref()
                    .is_none_or(|names| names.contains(path)),
                "outside approved outputs"
            );
            g.output.as_ref().context("missing output directory")
        };
        let mut trace = Trace::Plain;
        let result = match (self.entry.needs[name].as_str(), op) {
            ("ReadDir", "waitFile" | "waitText") => {
                let condition = if op == "waitFile" {
                    toolkit::Wait::File(args[1].int())
                } else {
                    toolkit::Wait::Text(args[1].text())
                };
                let until = *self.wait_deadline.get_or_insert_with(|| {
                    std::time::Instant::now() + std::time::Duration::from_millis(g.wait_ms)
                });
                json!(toolkit::wait(root(), args[0].text(), condition, until)?)
            }
            ("ReadDir", "log" | "failures") => {
                let page = crate::logs::page(
                    root(),
                    op,
                    args[0].text(),
                    args[1].text(),
                    args[2].int(),
                    args[3].truth(),
                )?;
                trace = Trace::fields([("lines".into(), Trace::path(args[0].text()))].into());
                page
            }
            ("ReadDir", "stat") => toolkit::stat(root(), args[0].text())?,
            ("ReadDir", "exists") => json!(toolkit::exists(root(), args[0].text())?),
            ("ReadDir", "list") => toolkit::list(root(), args[0].text())?,
            ("ReadDir", "projects") => toolkit::projects(root(), args[0].text())?,
            ("ReadDir", "instructions") => toolkit::instructions(root(), args[0].text())?,
            ("ReadDir", "lines" | "tail") => toolkit::excerpt(
                root(),
                args[0].text(),
                args[1].int(),
                args.get(2).map(Data::int),
            )?,
            ("ReadDir", "read") => {
                let path = args[0].text();
                let view = if let Some(files) = &g.pinned {
                    privacy::View {
                        text: files
                            .get(path)
                            .context("read outside approved snapshot")?
                            .clone(),
                        hidden: vec![],
                    }
                } else {
                    toolkit::document(root(), path).with_context(|| format!("read '{path}'"))?
                };
                let mut doc = json!({"path":path,"redactions":view.hidden.len()});
                doc["text"] = Value::String(view.text);
                doc
            }
            ("ReadDir", "files") => toolkit::files(
                root(),
                args.first().map_or("**/*", Data::text),
                args.get(1).map_or(0, Data::int),
            )?,
            ("ReadDir", "search") => {
                let hits = toolkit::search(
                    root(),
                    args[0].text(),
                    args.get(1).map_or("**/*", Data::text),
                    args[2].truth(),
                    self.preview,
                    self.contract.complete_search,
                )?;
                if g.answer_only && hits.incomplete() {
                    return Err(privacy::Blocked::new("incompleteSearch").into());
                }
                return Ok(Data::Hits(Rc::new(hits)));
            }
            ("WriteDir", "create" | "copy") => {
                let (path, text, origin) = if op == "copy" {
                    (
                        args[1].text(),
                        args[0].val()["text"].as_str().unwrap(),
                        args[0].trace().field("text").clone(),
                    )
                } else {
                    (args[0].text(), args[1].text(), args[1].trace())
                };
                toolkit::create(output(path)?, path, text.as_bytes(), &origin)?;
                json!(path)
            }
            ("Git", "plan" | "propose") => {
                let source_replacement = args[2].trace().trusted();
                let extra = args.get(3).map(Data::trace).unwrap_or_default();
                let mut args = args.into_iter().map(Data::value);
                let mut edits = vec![crate::git::Edit {
                    source_replacement,
                    path: owned(args.next()),
                    old: owned(args.next()),
                    replacement: owned(args.next()),
                }];
                if let Some(Value::Array(also)) = args.next() {
                    for (i, mut row) in also.into_iter().enumerate() {
                        let mut field = |name: &str| owned(Some(row[name].take()));
                        edits.push(crate::git::Edit {
                            source_replacement: extra.index(i).field("replacement").trusted(),
                            path: field("path"),
                            old: field("old"),
                            replacement: field("replacement"),
                        });
                    }
                }
                g.git.edit(edits, op == "propose", &mut trace)?
            }
            ("Git", "withdraw") => g.git.withdraw()?,
            ("Git", "apply") => g.git.apply()?,
            ("Git", "undo") => g.git.undo()?,
            ("Git", "branch") => g.git.branch()?,
            ("Git", "status") => g.git.status()?,
            ("Git", "changed") => g.git.changed(args[0].text(), args[1].truth())?,
            ("Git", "diff") => g.git.diff(args[0].text(), args[1].truth(), &mut trace)?,
            ("Git", "log") => g.git.log(args[0].int())?,
            ("Tool", "run") => g.tool.run()?,
            ("Tool", "capture") => g.store.as_ref().unwrap().capture(&g.tool)?,
            ("RetainedOutput", "read") => g
                .store
                .as_ref()
                .unwrap()
                .read(args[0].int(), args[1].int())?,
            ("Project", "verify") => g.project.as_ref().context("missing project")?.verify(
                &g.git,
                g.proposal.as_deref().context("missing proposal")?,
                &g.test_inputs,
                args[0].int(),
            )?,
            ("Project", "test") => g
                .project
                .as_ref()
                .context("missing project")?
                .test(args[0].val(), args[1].int())?,
            ("WriteDir", "writeJson") => {
                let path = args[0].text().to_owned();
                let origin = args[1].trace();
                toolkit::write_json(
                    output(&path)?,
                    &path,
                    &args.into_iter().nth(1).unwrap().value(),
                    &origin,
                )?;
                json!(path)
            }
            ("OS", "info") => system::info()?,
            ("OS", "disk") => system::disk(Path::new(&g.disk))?,
            ("OS", "cpuTemperature") => system::temperature(g.sensor.as_deref().map(Path::new))?,
            ("OS", "memory") => system::memory()?,
            ("OS", "uptime") => system::uptime()?,
            ("SSH", _) => {
                let ty = &crate::catalog::find("SSH", op).unwrap().result;
                let reply = adapters::remote(&g.ssh, g.ssh_config.as_deref(), &g.alias, op)?;
                privacy::external_value(&reply)?;
                return typed(self.program, ty, reply, "SSH response");
            }
            ("Cron", _) => {
                ensure!(
                    op != "install" || args[0].text() == g.approved,
                    "schedule differs from approved --install-cron"
                );
                adapters::cron(
                    &g.job,
                    args[0].text(),
                    (op == "install").then_some(g.crontab.as_str()),
                )?
            }
            _ => unreachable!(),
        };
        match self.entry.needs[name].as_str() {
            "ReadDir"
                if matches!(op, "read" | "lines" | "tail")
                    && result["path"].as_str().is_some_and(privacy::is_source) =>
            {
                trace = Trace::Source;
            }
            "ReadDir" | "WriteDir" => (), // screened by path
            "Git" => trace.value(&result)?,
            "Tool" => (), // both streams screened together before constructing Run
            _ => privacy::value(&result)?,
        }
        // Check externally supplied Git codes against the closed set used
        // by exhaustive matches. Other adapters generate their own values.
        if self.entry.needs[name] == "Git" && op == "status" {
            let ty = &crate::catalog::find("Git", "status").unwrap().result;
            return typed(self.program, ty, result, "Git status");
        }
        Ok(Data::tagged(result, trace))
    }
    // Every match of a search, or the values of any other array.
    fn items(&mut self, x: &Expr) -> Result<Data> {
        visited(self.eval(x)?)
    }
    fn collect(
        &mut self,
        values: Data,
        body: &Expr,
        name: &str,
        guard: Option<&Expr>,
    ) -> Result<Data> {
        if let Some(done) = crate::loops::collect(
            &values,
            body,
            name,
            guard,
            false,
            &self.env,
            &mut self.remaining,
        ) {
            return done;
        }
        self.collect_slow(values, body, name, guard)
    }
    fn collect_slow(
        &mut self,
        values: Data,
        body: &Expr,
        name: &str,
        guard: Option<&Expr>,
    ) -> Result<Data> {
        let mut rows = vec![];
        let mut trace = Trace::Plain;
        let slot = self.env.names[name];
        let fast =
            guard.and_then(|test| crate::filter::predicate(test, name, &values, Some(&self.env)));
        for i in 0..values.len() {
            self.tick()?;
            if fast.as_ref().is_some_and(|f| !f(i)) {
                continue;
            }

            self.env.values[slot] = Some(values.at(i)?);
            if let (None, Some(test)) = (&fast, guard) {
                if !self.eval(test)?.truth() {
                    continue;
                }
            }
            let item = self.eval(body)?;
            trace.push(rows.len(), item.trace());
            rows.push(item.value());
        }
        self.env.remove(name);
        Ok(Data::tagged(Value::Array(rows), trace))
    }
    fn eval(&mut self, e: &Expr) -> Result<Data> {
        use Expr::*;
        Ok(match e {
            Var(n) => self.env.values[n.slot()].as_ref().unwrap().clone(),
            Num(f) => Data::Float(*f),
            Int(i) => Data::Int(*i),
            Bool(b) => Data::Bool(*b),
            Str(s) => Data::tagged(json!(s), Trace::Literal),
            Null => Value::Null.into(),
            Interpolate(parts) => {
                let mut text = String::new();
                let mut traces = Vec::with_capacity(parts.len());
                for x in parts {
                    let part = self.eval(x)?;
                    traces.push(if matches!(x, Int(_) | Num(_) | Bool(_)) {
                        Trace::Literal
                    } else {
                        part.trace()
                    });
                    match part.str() {
                        Some(s) => append(&mut text, s)?,
                        None => {
                            let limit = MAX_TEXT - text.len();
                            let piece = crate::json::bounded(&part.value(), limit)?;
                            append(&mut text, &piece)?;
                        }
                    }
                }
                Data::tagged(Value::String(text), Trace::combine(traces))
            }
            Match(subject, arms) => {
                let subject = self.eval(subject)?;
                let trace = subject.trace();
                let mut obj = subject.value();
                if let Some(tag) = obj.as_str() {
                    let arm = arms
                        .iter()
                        .find(|arm| arm.literal && arm.tag == tag)
                        .context("unknown literal case")?;
                    return self.eval(&arm.value);
                }
                let tag = obj["kind"].as_str().context("expected variant")?;
                let arm = arms
                    .iter()
                    .find(|arm| arm.tag == tag)
                    .context("missing case")?;
                let (_, fields) = self
                    .program
                    .records
                    .constructor(tag)
                    .context("unknown variant")?;
                for (name, (key, _)) in arm.names.iter().zip(fields) {
                    self.env.insert(
                        name,
                        Data::tagged(obj[key].take(), trace.field(key).clone()),
                    );
                }
                let value = self.eval(&arm.value);
                for name in &arm.names {
                    self.env.remove(name);
                }
                value?
            }
            Catch(call, binding, fallback) => match self.eval(call) {
                Ok(value) => value,
                Err(err) => {
                    let Some(error) = err.downcast_ref::<Recoverable>() else {
                        return Err(err);
                    };
                    self.env.insert(
                        binding,
                        json!({"code":error.code,"message":error.message}).into(),
                    );
                    let result = self.eval(fallback);
                    self.env.remove(binding);
                    result?
                }
            },
            Neg(x) => match self.eval(x)? {
                Data::Int(n) => Data::Int(n.checked_neg().context("integer overflow")?),
                Data::Tagged(ref v, _) if v.is_i64() => Data::Int(
                    v.as_i64()
                        .unwrap()
                        .checked_neg()
                        .context("integer overflow")?,
                ),
                v => Data::Float(-v.float()),
            },
            Not(x) => Data::Bool(!self.eval(x)?.truth()),
            Binary(op, l, r) => {
                let a = self.eval(l)?;
                if op == "??" {
                    return if a.is_null() { self.eval(r) } else { Ok(a) };
                }
                if (op == "and" && !a.truth()) || (op == "or" && a.truth()) {
                    return Ok(a);
                }
                if let Str(text) = r.as_ref() {
                    if let (Some(a), "==" | "!=") = (a.str(), op.as_str()) {
                        return Ok(Data::Bool((a == text) == (op == "==")));
                    }
                }
                binary(op, a, self.eval(r)?)?
            }
            Call(name, args) => self.invoke(name, args)?,
            Try(x) => self.eval(x)?,
            ModuleCall(n, op, args) => {
                let spec = crate::module::for_kind(&self.entry.needs[n])
                    .and_then(|m| m.methods.get(op))
                    .context("missing module method")?;
                let mut inputs = json!({});
                let mut origins = BTreeMap::new();
                for ((_, arg), i) in args
                    .iter()
                    .zip(crate::syntax::positions(args, &spec.params)?)
                {
                    let (name, ty) = &spec.params[i];
                    let data = self.eval(arg)?;
                    origins.insert(name.clone(), data.trace());
                    let mut v = data.value();
                    check::validate(&self.program.records, ty, &mut v, "module input")?;
                    inputs[name] = v;
                }
                self.charge_call()?;
                crate::control::note(&self.grants.audit, &self.entry.needs[n], op);
                Trace::fields(origins).value(&inputs)?;
                let mut result = self
                    .grants
                    .mcp
                    .as_ref()
                    .context("missing module grant")?
                    .call(op, spec, inputs)
                    .map_err(|e| {
                        if crate::limits::cancel_discovery() {
                            recoverable("ModuleError", e)
                        } else {
                            e
                        }
                    })?;
                privacy::external_value(&result)?;
                check::validate(
                    &self.program.records,
                    &spec.result,
                    &mut result,
                    "module response",
                )
                .map_err(|_| anyhow::anyhow!("invalid module result shape"))?;
                crate::limits::accept_reply();
                result.into()
            }
            Method(n, m, args) => {
                if n == "text" {
                    if let ([value], "length") = (args.as_slice(), m.as_str()) {
                        let value = self.eval(value)?;
                        return Ok(Data::Int(i64::try_from(value.text().chars().count())?));
                    }
                    if let ([value, param], Some(test)) = (args.as_slice(), text_test(m)) {
                        let value = self.eval(value)?;
                        if let Str(param) = param {
                            return Ok(Data::Bool(test(value.text(), param)));
                        }
                        return Ok(Data::Bool(test(value.text(), self.eval(param)?.text())));
                    }
                }
                let inputs = args.iter().map(|x| self.eval(x)).collect::<Result<_>>()?;
                if !matches!(n.as_str(), "text" | "json") {
                    self.charge_call()?;
                    crate::control::note(&self.grants.audit, &self.entry.needs[n], m);
                }
                self.method(n, m, inputs).map_err(|mut error| {
                    // A capture may have launched even if the transport failed.
                    if matches!(m.as_str(), "capture" | "apply" | "undo") {
                        return error;
                    }
                    if matches!(
                        m.as_str(),
                        "read"
                            | "lines"
                            | "tail"
                            | "log"
                            | "failures"
                            | "stat"
                            | "exists"
                            | "waitText"
                            | "waitFile"
                    ) {
                        if let (Some(Str(path)), Some(blocked)) =
                            (args.first(), error.downcast_mut::<privacy::Blocked>())
                        {
                            blocked.at(path);
                        }
                    }
                    recoverable(
                        match (n.as_str(), m.as_str()) {
                            ("json", "at") => "DecodeError",
                            ("json", _) => "EncodeError",
                            _ => "IOError",
                        },
                        error,
                    )
                })?
            }
            Decode(ty, x) => {
                let input = self.eval(x)?;
                if !matches!(x.as_ref(),Field(v,_) if matches!(v.as_ref(),Try(_))) {
                    privacy::text(input.text())?;
                }
                (|| -> Result<Data> {
                    if let Ty::List(inner) = ty {
                        if let Ty::Record(name) = inner.as_ref() {
                            if let Some(rows) = self
                                .program
                                .records
                                .get(name)
                                .and_then(|fields| Rows::decode(fields, input.text()))
                            {
                                let mut rows = rows?;
                                rows.screen_records()?;
                                return Ok(Data::Table(Rc::new(rows)));
                            }
                        }
                    }
                    Ok(if *ty == Ty::Array {
                        Data::Array(Rc::new(
                            serde_json::from_str(input.text())
                                .context("expected JSON array of float64")?,
                        ))
                    } else {
                        let value = crate::json::parse(input.text().as_bytes())?;
                        privacy::value(&value)?;
                        typed(self.program, ty, value, "$")?
                    })
                })()
                .map_err(|e| recoverable("DecodeError", e))?
            }
            Reduce(kind, id, x) => {
                let value = if let Some(kernel) = self.contract.reductions.get(id) {
                    let Collect(body, name, source, guard) = x.as_ref() else {
                        unreachable!()
                    };
                    let input = self.items(source)?;
                    if self.remaining >= input.len() {
                        let mut args = vec![input];
                        for (name, _) in &kernel.params[1..] {
                            args.push(self.env.get(name).unwrap().clone());
                        }
                        let result = self.call(kernel, args)?;
                        return Ok(if *kind == Reduction::Count {
                            json!(result.float() as i64).into()
                        } else {
                            result
                        });
                    }
                    // A failed up-front reservation could hide an earlier
                    // projection error. Reuse the input on the checked path.
                    self.collect(input, body, name, guard.as_deref())?
                } else if let (Reduction::Count, Collect(body, name, source, guard)) =
                    (kind, x.as_ref())
                {
                    let input = self.items(source)?;
                    if let Some(done) = crate::loops::collect(
                        &input,
                        body,
                        name,
                        guard.as_deref(),
                        true,
                        &self.env,
                        &mut self.remaining,
                    ) {
                        return done;
                    }
                    self.collect_slow(input, body, name, guard.as_deref())?
                } else {
                    self.eval(x)?
                };
                if *kind != Reduction::Count {
                    return numeric_reduce(
                        value,
                        *kind,
                        self.contract.integer_reductions.contains(id),
                    );
                }
                let count = if let Data::Hits(h) = value {
                    complete(&h)?;
                    i64::try_from(h.total)?
                } else {
                    i64::try_from(value.len())?
                };
                json!(count).into()
            }
            Field(x, k) | OptionalField(x, k) => {
                let object = self.eval(x)?;
                if let Data::Fields(fields) = object {
                    return Ok(fields[k].clone());
                }
                if let Data::Hits(search) = object {
                    return match k.as_str() {
                        "skipped" => Ok(search.exclusions()?.into()),
                        "hiddenPaths" => Ok(Data::Int(i64::try_from(search.hidden_paths)?)),
                        _ => bail!("unknown search field"),
                    };
                }
                if let Data::Row(rows, i) = object {
                    let col = rows.column(k);
                    return Ok(match rows.data(col) {
                        Column::Int(xs) => Data::Int(xs[i]),
                        Column::Bool(xs) => Data::Bool(xs[i] != 0),
                        Column::Float(xs) => Data::Float(xs[i]),
                        Column::Text(_) => Data::Cell(rows, u32::try_from(col)?, i),
                    });
                }
                let (mut obj, trace) = match object {
                    Data::Val(obj) => (obj, Trace::Plain),
                    Data::Tagged(obj, t) => (obj, t.field(k).clone()),
                    _ => unreachable!(),
                };
                if obj.is_null() {
                    return Ok(Value::Null.into());
                }
                if matches!(k.as_str(), "stdout" | "stderr") && obj.get(k).is_none() {
                    bail!("incomplete capture: {k} unavailable, check complete before reading streams");
                }
                if let Some(v) = Rc::get_mut(&mut obj) {
                    Data::tagged(v[k].take(), trace)
                } else {
                    Data::tagged(obj[k].clone(), trace)
                }
            }
            Map(items) => {
                let mut map = serde_json::Map::new();
                let mut origins = BTreeMap::new();
                for (key, value) in items {
                    let key = self.eval(key)?.map_key();
                    let data = self.eval(value)?;
                    if data.trace() != Trace::Plain {
                        origins.insert(key.clone(), (false, data.trace()));
                    }
                    map.insert(key, data.value());
                }
                let trace = if origins.is_empty() {
                    Trace::Plain
                } else {
                    Trace::Map(Rc::new(origins))
                };
                Data::tagged(Value::Object(map), trace)
            }
            Keys(map, domain) | Values(map, domain) => {
                let input = self.eval(map)?;
                let entries = input.val().as_object().context("expected map")?;
                let keys = matches!(e, Keys(..));
                let trace = input.trace();
                let integer = *domain.get().context("missing map key type")?;
                if trace != Trace::Plain && !(keys && integer) {
                    let mut names: Vec<_> = entries.keys().collect();
                    if integer {
                        names
                            .sort_unstable_by_key(|k| k.parse::<i64>().expect("validated map key"));
                    } else {
                        names.sort_unstable();
                    }
                    return Data::list(names.into_iter().map(|k| {
                        Ok(if keys {
                            let t = if trace.source_key(k) {
                                Trace::Source
                            } else {
                                Trace::Plain
                            };
                            Data::tagged(Value::String(k.clone()), t)
                        } else {
                            Data::tagged(entries[k].clone(), trace.field(k).clone())
                        })
                    }));
                }
                let values = if integer {
                    let mut rows = entries
                        .iter()
                        .map(|(k, v)| Ok((k.parse::<i64>()?, v)))
                        .collect::<Result<Vec<_>>>()?;
                    rows.sort_unstable_by_key(|&(k, _)| k);
                    rows.into_iter()
                        .map(|(k, v)| if keys { Value::from(k) } else { v.clone() })
                        .collect()
                } else {
                    let mut rows = entries.iter().collect::<Vec<_>>();
                    rows.sort_unstable_by_key(|&(k, _)| k);
                    rows.into_iter()
                        .map(|(k, v)| {
                            if keys {
                                Value::String(k.clone())
                            } else {
                                v.clone()
                            }
                        })
                        .collect()
                };
                Value::Array(values).into()
            }
            Take(x, n) => {
                let input = self.items(x)?;
                let n = self.eval(n)?.int();
                ensure!(n >= 0, "take expects a nonnegative count");
                let len = input.len().min(usize::try_from(n).unwrap_or(usize::MAX));
                if len == input.len() {
                    input
                } else {
                    match input {
                        Data::Array(a) => Data::Array(Rc::new(a[..len].to_vec())),
                        Data::Packed(xs) => {
                            Value::Array((0..len).map(|i| xs.get(i)).collect()).into()
                        }
                        Data::Table(rows) => {
                            Value::Array((0..len).map(|i| rows.object(i)).collect()).into()
                        }
                        Data::Selected(lines, t) => {
                            Data::tagged(lines.prefix(len), t.select(0..len))
                        }
                        Data::Tagged(v, t) => Data::tagged(
                            Value::Array(v.as_array().unwrap()[..len].to_vec()),
                            t.select(0..len),
                        ),
                        Data::Val(v) => Value::Array(v.as_array().unwrap()[..len].to_vec()).into(),
                        _ => unreachable!("checked array"),
                    }
                }
            }
            Get(x, i) => {
                let input = self.items(x)?;
                if let Data::Tagged(obj, trace) = &input {
                    if obj.is_object() {
                        let key = self.eval(i)?.map_key();
                        return Ok(Data::tagged(
                            obj.get(&key).cloned().unwrap_or(Value::Null),
                            trace.field(&key).clone(),
                        ));
                    }
                }
                if let Data::Val(ref obj) = input {
                    if obj.is_object() {
                        let key = self.eval(i)?;
                        let found = match key.str() {
                            Some(key) => obj.get(key),
                            None => obj.get(key.map_key()),
                        };
                        return Ok(found.cloned().unwrap_or(Value::Null).into());
                    }
                }
                match usize::try_from(self.eval(i)?.int()) {
                    Ok(index) if index < input.len() => input.at(index)?,
                    _ => Value::Null.into(),
                }
            }
            Index(x, i) => self
                .items(x)?
                .at(usize::try_from(self.eval(i)?.int()).context("negative index")?)?,
            List(values) => Data::list(values.iter().map(|v| self.eval(v)))?,
            Collect(body, name, source, guard) => {
                let values = self.items(source)?;
                self.collect(values, body, name, guard.as_deref())?
            }
            SortBy(source, name, body, descending) => {
                let values = self.items(source)?;
                let reverse = self.eval(descending)?.truth();
                // A key expression may itself call a granted operation.
                // Compute exactly once per item in source order, never inside a comparison.
                let mut order = Vec::new();
                let slot = self.env.names[name];
                for i in 0..values.len() {
                    self.tick()?;
                    self.env.values[slot] = Some(values.at(i)?);
                    order.push((self.eval(body)?.value(), i));
                }
                self.env.remove(name);
                order.sort_by(|(a, _), (b, _)| {
                    let cmp = compare_keys(a, b);
                    if reverse {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
                Data::list(order.into_iter().map(|(_, i)| values.at(i)))?
            }
            Output(fields) => {
                let mut obj = BTreeMap::new();
                let mut search = false;
                for (k, x) in fields {
                    let field = self.eval(x)?;
                    search |= matches!(field, Data::Hits(_) | Data::Fields(_));
                    obj.insert(k.clone(), field);
                }
                if search {
                    Data::Fields(Rc::new(obj))
                } else {
                    let trace =
                        Trace::fields(obj.iter().map(|(k, v)| (k.clone(), v.trace())).collect());
                    Data::tagged(
                        Value::Object(obj.into_iter().map(|(k, v)| (k, v.value())).collect()),
                        trace,
                    )
                }
            }
            Record(n, fields) => {
                let mut obj = json!({});
                let mut origins = BTreeMap::new();
                for (k, x) in fields {
                    let item = self.eval(x)?;
                    origins.insert(k.clone(), item.trace());
                    obj[k] = item.value();
                }
                check::validate(&self.program.records, &Ty::Record(n.clone()), &mut obj, n)?;
                Data::tagged(obj, Trace::fields(origins))
            }
        })
    }
    fn block(&mut self, body: &[Stmt]) -> Result<Flow> {
        let mut flow = Flow::Next;
        for (line, s) in body {
            flow = self.statement(s).with_context(|| format!("line {line}"))?;
            if !matches!(flow, Flow::Next) {
                break;
            }
        }
        for (_, s) in body {
            if let Statement::Let(n, _, _) = s {
                self.env.values[n.slot()] = None;
            }
        }
        Ok(flow)
    }
    fn statement(&mut self, s: &Statement) -> Result<Flow> {
        use Statement::*;
        match s {
            Let(n, _, x) | Set(n, x) => {
                let v = self.eval(x)?;
                self.env.values[n.slot()] = Some(v);
            }
            Put(name, key, value) => {
                let k = self.eval(key)?;
                let value = self.eval(value)?;
                let slot = self.env.values[name.slot()]
                    .as_mut()
                    .context("missing map")?;
                let source_key = k.trace() == Trace::Source;
                if source_key || value.trace() != Trace::Plain || slot.trace() != Trace::Plain {
                    let key = k.map_key();
                    let (mut map, mut fields) = match slot {
                        Data::Val(v) => (std::mem::take(v), Rc::default()),
                        Data::Tagged(v, Trace::Map(t)) => (std::mem::take(v), std::mem::take(t)),
                        _ => bail!("expected map"),
                    };
                    Rc::make_mut(&mut fields).insert(key.clone(), (source_key, value.trace()));
                    Rc::make_mut(&mut map)
                        .as_object_mut()
                        .context("expected map")?
                        .insert(key, value.value());
                    *slot = Data::Tagged(map, Trace::Map(fields));
                    return Ok(Flow::Next);
                }
                let v = value.value();
                let Data::Val(map) = slot else {
                    bail!("missing map")
                };
                let entries = Rc::make_mut(map).as_object_mut().context("expected map")?;
                // Copy the key only when it is new.
                match k.str().and_then(|k| entries.get_mut(k)) {
                    Some(old) => *old = v,
                    None => {
                        entries.insert(k.map_key(), v);
                    }
                }
            }
            Push(name, value) => {
                let value = self.eval(value)?;
                let array = self.env.values[name.slot()]
                    .as_mut()
                    .context("missing array")?;
                if value.trace() != Trace::Plain || array.trace() != Trace::Plain {
                    let len = array.len();
                    let mut trace = match array {
                        Data::Tagged(_, t) | Data::Selected(_, t) => std::mem::take(t),
                        _ => Trace::Plain,
                    };
                    trace.push(len, value.trace());
                    let mut a = match array {
                        Data::Val(v) | Data::Tagged(v, _) => std::mem::take(v),
                        _ => Rc::new(array.clone().value()),
                    };
                    Rc::make_mut(&mut a)
                        .as_array_mut()
                        .context("expected array")?
                        .push(value.value());
                    *array = Data::Tagged(a, trace);
                    return Ok(Flow::Next);
                }
                // Preserve compact storage when the value fits. A nullable
                // array may have to switch to general storage on its first null.
                match (&mut *array, &value) {
                    (Data::Table(items), Data::Row(rows, index)) => {
                        Rc::make_mut(items).append_rows(rows, &[*index]);
                        return Ok(Flow::Next);
                    }
                    (Data::Table(items), Data::Val(v)) if items.accepts(v) => {
                        Rc::make_mut(items).append_object(value.value());
                        return Ok(Flow::Next);
                    }
                    (Data::Array(items), Data::Float(f)) => {
                        Rc::make_mut(items).push(*f);
                        return Ok(Flow::Next);
                    }
                    (Data::Val(v), Data::Float(f)) if v.as_array().is_some_and(Vec::is_empty) => {
                        *array = Data::Array(Rc::new(vec![*f]));
                        return Ok(Flow::Next);
                    }
                    (Data::Packed(items), _) if !value.is_null() => {
                        Rc::make_mut(items)
                            .push(value.value())
                            .context("mixed array storage")?;
                        return Ok(Flow::Next);
                    }
                    (Data::Val(_), _) => (),
                    _ => *array = array.clone().value().into(),
                }
                let Data::Val(items) = array else {
                    bail!("expected array")
                };
                Rc::make_mut(items)
                    .as_array_mut()
                    .context("expected array")?
                    .push(value.value());
            }
            Throw(code, message) => {
                // Computing the message can itself fail. Only a completed
                // throw carries evidence of an explicit refusal.
                let message = self.eval(message)?.text().to_owned();
                return Err(Recoverable {
                    code,
                    message,
                    explicit: true,
                }
                .into());
            }
            Return(x) => return Ok(Flow::Return(self.eval(x)?)),
            Effect(x) => {
                self.eval(x)?;
            }
            If(test, yes, no) => {
                let body = if self.eval(test)?.truth() { yes } else { no };
                return self.block(body);
            }
            While(test, body) => {
                if let Some(done) =
                    crate::loops::try_while(test, body, &mut self.env, &mut self.remaining)
                {
                    done?;
                    return Ok(Flow::Next);
                }
                while self.eval(test)?.truth() {
                    self.tick()?;
                    match self.block(body)? {
                        Flow::Break => break,
                        result @ Flow::Return(_) => return Ok(result),
                        _ => (),
                    }
                }
            }
            Loop(it, source, body) => {
                // Keep the original buffer alive even if an interpreted
                // statement reassigns the source during this iteration.
                let values = visited(self.env.get(source).unwrap().clone())?;
                if let Some(done) = crate::loops::try_run(
                    it,
                    &values,
                    body,
                    &mut self.env,
                    &mut self.remaining,
                    &mut self.jit,
                ) {
                    done?;
                    return Ok(Flow::Next);
                }
                let slot = self.env.names[it];
                for i in 0..values.len() {
                    self.tick()?;
                    self.env.values[slot] = Some(values.at(i)?);
                    match self.block(body)? {
                        Flow::Break => break,
                        result @ Flow::Return(_) => return Ok(result),
                        _ => (),
                    }
                }
                self.env.remove(it);
            }
            Break => return Ok(Flow::Break),
            Continue => return Ok(Flow::Continue),
        }
        Ok(Flow::Next)
    }
}
pub fn run(
    program: &Program,
    contract: &check::Contract,
    entry: &Item,
    inputs: Vec<Data>,
    grants: Grants,
    result: Ty,
    compact: bool,
) -> Result<Value> {
    prepare(program, contract, entry, result, compact)(inputs, grants)
}

// A prepared invocation retains machine code only. Inputs, permissions,
// frame bindings and every budget are private to the individual call.
pub(crate) fn prepare<'a>(
    program: &'a Program,
    contract: &'a check::Contract,
    entry: &'a Item,
    result: Ty,
    compact: bool,
) -> impl FnMut(Vec<Data>, Grants) -> Result<Value> + 'a {
    let mut jit = None;
    move |inputs, grants| {
        let mut host = Host {
            contract,
            program,
            entry,
            depth: 0,
            remaining: grants.max_steps,
            wait_deadline: None,
            grants,
            env: Frame::new(entry),
            jit: jit.take(),
            preview: result.contains_search(),
        };
        let value = if contract.kernels.contains(&entry.name) {
            host.call(entry, inputs)
        } else {
            host.interpret(entry, inputs)
        };
        jit = host.jit;
        let answer = value?.output(compact, &result, &program.records)?;
        Trace::Source.value(&answer)?;
        if let Some(budget) = &host.grants.budget {
            budget.update(host.remaining, host.grants.calls_left);
        }
        Ok(answer)
    }
}
