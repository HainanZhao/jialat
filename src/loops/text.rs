// Borrow text from input snapshots and captured bindings for one plan.
// The numeric slots never contain pointers. None of these operations enter
// the native code cache, whose lifetime can exceed that of the inputs.
use super::{message, Kind, Plan, Slot, Step};
use crate::{
    rows::{Column, SelectedLines},
    runtime::{Data, Frame},
    syntax::{Expr, Ty},
};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Copy)]
pub(super) enum Text<'a> {
    Constant(&'a str),
    Lines(&'a [Value]),
    Selected(&'a SelectedLines),
    Column(&'a [String]),
    Field(usize),
}

impl<'a> Text<'a> {
    fn read(self, i: usize, fields: &[&'a str]) -> &'a str {
        match self {
            Self::Constant(s) => s,
            Self::Lines(xs) => xs[i].as_str().expect("checked string input"),
            Self::Selected(xs) => xs.get(i).as_str().expect("selected string"),
            Self::Column(xs) => &xs[i],
            Self::Field(slot) => fields[slot],
        }
    }
}

pub(super) enum Bindings<'a> {
    Types(&'a BTreeMap<String, Ty>),
    Values(&'a Frame<'a>),
}

impl<'a> Bindings<'a> {
    pub(super) fn scalar(&self, name: &str) -> Option<(Kind, i64)> {
        match self {
            Self::Types(types) => match types.get(name)? {
                Ty::Int => Some((Kind::Int, 0)),
                Ty::Bool => Some((Kind::Bool, 0)),
                _ => None,
            },
            Self::Values(env) => match env.get(name)? {
                Data::Int(v) => Some((Kind::Int, *v)),
                Data::Bool(b) => Some((Kind::Bool, i64::from(*b))),
                _ => None,
            },
        }
    }
    pub(super) fn string(&self, name: &str) -> Option<&'a str> {
        match self {
            Self::Types(types) => (types.get(name)? == &Ty::String).then_some(""),
            Self::Values(env) => env.get(name)?.str(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Length(usize, usize),
    Trim(usize, usize),
    Index(usize, usize, usize, usize),
    Split {
        dst: usize,
        input: usize,
        separator: usize,
        index: usize,
        line: usize,
    },
    Lookup(usize, usize, usize, usize),
    Store(usize, usize, usize),
    Increment {
        map: usize,
        key: usize,
        default: usize,
        delta: usize,
        line: usize,
    },
    Append(usize, Slot),
    Count,
}

type Predicate<'a> = Box<dyn Fn(usize, &[&'a str]) -> bool + 'a>;

fn literal_contains(expr: &Expr) -> Option<(&str, &str)> {
    let Expr::Method(owner, name, args) = expr else {
        return None;
    };
    let [Expr::Var(source), Expr::Str(needle)] = args.as_slice() else {
        return None;
    };
    (owner == "text" && name == "contains").then_some((source, needle))
}

fn contains(needle: &str) -> impl Fn(&[u8]) -> bool + '_ {
    let finder = memchr::memmem::Finder::new(needle);
    let needle = needle.as_bytes();
    move |bytes| {
        // Short lines often start with the literal or have no candidate.
        // The linear-time finder handles long lines and repeated prefixes.
        if bytes.len() > 32 || needle.is_empty() {
            return finder.find(bytes).is_some();
        }
        let Some(end) = bytes.len().checked_sub(needle.len()) else {
            return false;
        };
        let at = if bytes[0] == needle[0] {
            0
        } else if let Some(at) = memchr::memchr(needle[0], &bytes[1..end + 1]) {
            at + 1
        } else {
            return false;
        };
        bytes[at..].starts_with(needle) || finder.find(&bytes[at + 1..]).is_some()
    }
}

#[derive(Default)]
pub(super) struct State<'a> {
    pub sources: Vec<Text<'a>>,
    tests: Vec<Predicate<'a>>,
    fields: Vec<&'a str>,
    pub ints: Vec<&'a [i64]>,
    pub maps: Vec<(&'a str, Rc<Value>)>,
    pub arrays: Vec<(&'a str, Output)>,
    pub count: i64,
}

pub(super) enum Output {
    Lines(Vec<usize>),
    Int(Vec<i64>),
    Bool(Vec<u8>),
}

impl Output {
    pub fn finish(self, data: &Data) -> Data {
        match self {
            Self::Lines(indices) => {
                let trace = data.trace().select(indices.iter().copied());
                let selected = match data {
                    Data::Selected(xs, _) => xs.subset(indices),
                    Data::Val(xs) | Data::Tagged(xs, _) => SelectedLines::new(xs.clone(), indices),
                    _ => unreachable!("line source"),
                };
                Data::Selected(Rc::new(selected), trace)
            }
            Self::Int(xs) => Data::Packed(Rc::new(Column::Int(xs))),
            Self::Bool(xs) => Data::Packed(Rc::new(Column::Bool(xs))),
        }
    }
}

// The ordinary split checks the entire result before indexing. A byte bound
// proves that most inputs fit. Longer inputs still require a complete check.
fn field<'a>(input: &'a str, sep: &str, index: i64, line: usize) -> Result<&'a str> {
    let limit = crate::runtime::MAX_FIELDS;
    if input.len() >= limit - 1 {
        ensure!(
            input.split(sep).nth(limit).is_none(),
            "{}",
            message(line, &format!("split exceeds {limit} fields"))
        );
    }
    let n = usize::try_from(index).with_context(|| message(line, "negative index"))?;
    if n == 0 && sep.len() == 1 {
        let end = memchr::memchr(sep.as_bytes()[0], input.as_bytes()).unwrap_or(input.len());
        return Ok(&input[..end]);
    }
    input
        .split(sep)
        .nth(n)
        .with_context(|| message(line, &format!("index {n} out of bounds")))
}

impl<'a> State<'a> {
    // Only the two most recently lowered predicates can be joined. No
    // earlier instruction can refer to the removed right-hand predicate.
    pub(super) fn join_tests(&mut self, left: usize, right: usize, and: bool) -> bool {
        if right != left + 1 || right + 1 != self.tests.len() {
            return false;
        }
        let b = self.tests.pop().unwrap();
        let a = self.tests.pop().unwrap();
        self.tests.push(if and {
            Box::new(move |i, fields| a(i, fields) && b(i, fields))
        } else {
            Box::new(move |i, fields| a(i, fields) || b(i, fields))
        });
        true
    }
    pub(super) fn field_slot(&mut self) -> usize {
        let dst = self.fields.len();
        self.fields.push("");
        dst
    }
    #[inline]
    pub fn matches(&self, test: usize, i: usize) -> bool {
        self.tests[test](i, &self.fields)
    }

    pub(super) fn count_matches(&self, test: usize, len: usize) -> usize {
        let predicate = &self.tests[test];
        (0..len).filter(|&i| predicate(i, &self.fields)).count()
    }

    pub(super) fn select_lines(&mut self, out: usize, test: usize, len: usize) -> bool {
        let Output::Lines(positions) = &mut self.arrays[out].1 else {
            return false;
        };
        let predicate = &self.tests[test];
        for i in 0..len {
            if predicate(i, &self.fields) {
                positions.push(i);
            }
        }
        true
    }

    #[inline]
    pub fn execute(&mut self, op: &Action, slots: &mut [i64], i: usize) -> Result<()> {
        match *op {
            Action::Trim(dst, src) => {
                self.fields[dst] = self.sources[src].read(i, &self.fields).trim();
            }
            Action::Length(out, src) => {
                slots[out] = self.sources[src].read(i, &self.fields).chars().count() as i64;
            }
            Action::Index(out, column, index, line) => {
                let n = usize::try_from(slots[index])
                    .with_context(|| message(line, "negative index"))?;
                slots[out] = *self.ints[column]
                    .get(n)
                    .with_context(|| message(line, &format!("index {n} out of bounds")))?;
            }
            Action::Split {
                dst,
                input,
                separator,
                index,
                line,
            } => {
                let text = self.sources[input].read(i, &self.fields);
                let sep = self.sources[separator].read(i, &self.fields);
                self.fields[dst] = field(text, sep, slots[index], line)?;
            }
            Action::Lookup(out, map, key, default) => {
                let key = self.sources[key].read(i, &self.fields);
                slots[out] = self.maps[map]
                    .1
                    .get(key)
                    .and_then(Value::as_i64)
                    .unwrap_or(slots[default]);
            }
            Action::Store(map, key, value) => {
                let key = self.sources[key].read(i, &self.fields);
                let entries = Rc::make_mut(&mut self.maps[map].1).as_object_mut().unwrap();
                let value = Value::from(slots[value]);
                if let Some(old) = entries.get_mut(key) {
                    *old = value;
                } else {
                    entries.insert(key.to_owned(), value);
                }
            }
            Action::Increment {
                map,
                key,
                default,
                delta,
                line,
            } => {
                let key = self.sources[key].read(i, &self.fields);
                let entries = Rc::make_mut(&mut self.maps[map].1).as_object_mut().unwrap();
                let old = entries.get_mut(key);
                let n = old
                    .as_deref()
                    .and_then(Value::as_i64)
                    .unwrap_or(slots[default]);
                let next = n
                    .checked_add(slots[delta])
                    .with_context(|| message(line, "integer overflow or division by zero"))?;
                if let Some(old) = old {
                    *old = Value::from(next);
                } else {
                    entries.insert(key.to_owned(), Value::from(next));
                }
            }
            Action::Append(out, src) => match &mut self.arrays[out].1 {
                Output::Lines(xs) => xs.push(i),
                Output::Int(xs) => xs.push(slots[src.index]),
                Output::Bool(xs) => xs.push(u8::from(slots[src.index] != 0)),
            },
            Action::Count => self.count += 1,
        }
        Ok(())
    }
}

impl<'a> Plan<'a> {
    // A lookup immediately followed by addition can update one entry in a
    // single traversal. Require the same map and the same key source, even
    // when two distinct columns happen to contain identical strings.
    pub(super) fn increment(
        &self,
        code: &[Step],
        map: usize,
        key: usize,
        value: usize,
    ) -> Option<Action> {
        let [Step::Extra(Action::Lookup(tmp, read, source, default)), Step::Binary(dst, super::Op::Add, left, delta, line)] =
            code
        else {
            return None;
        };
        if *read != map || *dst != value || left != tmp || delta == tmp {
            return None;
        }
        if *source != key
            && !matches!((self.extra.sources[*source],self.extra.sources[key]),
            (Text::Column(x),Text::Column(y)) if std::ptr::eq(x,y))
        {
            return None;
        }
        Some(Action::Increment {
            map,
            key,
            default: *default,
            delta: *delta,
            line: *line,
        })
    }

    pub(super) fn split_field(
        &mut self,
        args: &'a [Expr],
        index: &'a Expr,
        code: &mut Vec<Step>,
        line: usize,
    ) -> Option<Slot> {
        let [input, separator] = args else {
            return None;
        };
        // A fallible index expression must run after split validates its cap.
        if !matches!(index, Expr::Var(_) | Expr::Int(_)) {
            return None;
        }
        let input = self.expr(input, code, line)?;
        let separator = self.expr(separator, code, line)?;
        let index = self.expr(index, code, line)?;
        if input.kind != Kind::Text || separator.kind != Kind::Text || index.kind != Kind::Int {
            return None;
        }
        let dst = self.extra.field_slot();
        code.push(Step::Extra(Action::Split {
            dst,
            input: input.index,
            separator: separator.index,
            index: index.index,
            line,
        }));
        Some(self.text(Text::Field(dst)))
    }

    pub(super) fn text(&mut self, source: Text<'a>) -> Slot {
        let index = self.extra.sources.len();
        self.extra.sources.push(source);
        Slot {
            kind: Kind::Text,
            index,
        }
    }

    // Both sides are infallible reads of the same string. Resolve the row
    // once and retain the source order and short-circuit behavior.
    pub(super) fn paired_contains(
        &mut self,
        left: &'a Expr,
        right: &'a Expr,
        and: bool,
        code: &mut Vec<Step>,
    ) -> Option<Slot> {
        let (name, first) = literal_contains(left)?;
        let (other, second) = literal_contains(right)?;
        if name != other {
            return None;
        }
        let slot = self.resolve(name)?;
        if slot.kind != Kind::Text {
            return None;
        }
        let source = self.extra.sources[slot.index];
        let (a, b) = (contains(first), contains(second));
        let test = self.extra.tests.len();
        self.extra.tests.push(Box::new(move |i, fields| {
            let bytes = source.read(i, fields).as_bytes();
            if and {
                a(bytes) && b(bytes)
            } else {
                a(bytes) || b(bytes)
            }
        }));
        let out = self.slot(Kind::Bool, 0);
        code.push(Step::Test(out.index, test));
        Some(out)
    }

    pub(super) fn test(
        &mut self,
        op: &str,
        left: Slot,
        right: Slot,
        code: &mut Vec<Step>,
    ) -> Option<Slot> {
        if left.kind != Kind::Text || right.kind != Kind::Text {
            return None;
        }
        let a = self.extra.sources[left.index];
        let b = self.extra.sources[right.index];
        let test = self.extra.tests.len();
        self.extra.tests.push(match op {
            "contains" => match b {
                Text::Constant(needle) => {
                    let matches = contains(needle);
                    Box::new(move |i, fields| matches(a.read(i, fields).as_bytes()))
                }
                _ => Box::new(move |i, f| a.read(i, f).contains(b.read(i, f))),
            },
            "startsWith" => Box::new(move |i, f| a.read(i, f).starts_with(b.read(i, f))),
            "endsWith" => Box::new(move |i, f| a.read(i, f).ends_with(b.read(i, f))),
            "==" => Box::new(move |i, f| a.read(i, f) == b.read(i, f)),
            "!=" => Box::new(move |i, f| a.read(i, f) != b.read(i, f)),
            _ => return None,
        });
        let out = self.slot(Kind::Bool, 0);
        code.push(Step::Test(out.index, test));
        Some(out)
    }

    pub(super) fn map(&mut self, name: &'a str) -> Option<usize> {
        let maps = &mut self.extra.maps;
        if let Some(pos) = maps.iter().position(|(n, _)| *n == name) {
            return Some(pos);
        }
        let values = match self.bindings {
            Bindings::Types(types) => {
                let Ty::Map(key, value) = types.get(name)? else {
                    return None;
                };
                if **key != Ty::String || **value != Ty::Int {
                    return None;
                }
                Rc::new(Value::Object(Default::default()))
            }
            Bindings::Values(env) => {
                let Data::Val(values) = env.get(name)? else {
                    return None;
                };
                values.as_object()?;
                values.clone()
            }
        };
        maps.push((name, values));
        Some(maps.len() - 1)
    }

    pub(super) fn lookup(
        &mut self,
        read: &'a Expr,
        default: &'a Expr,
        code: &mut Vec<Step>,
        line: usize,
    ) -> Option<Slot> {
        let Expr::Get(map, key) = read else {
            return None;
        };
        let Expr::Var(name) = map.as_ref() else {
            return None;
        };
        let id = self.map(name)?;
        let key = self.expr(key, code, line)?;
        // Do not evaluate a fallible default eagerly.
        if !matches!(default, Expr::Int(_) | Expr::Var(_)) {
            return None;
        }
        let default = self.expr(default, code, line)?;
        if key.kind != Kind::Text || default.kind != Kind::Int {
            return None;
        }
        let dst = self.slot(Kind::Int, 0);
        code.push(Step::Extra(Action::Lookup(
            dst.index,
            id,
            key.index,
            default.index,
        )));
        Some(dst)
    }

    pub(super) fn append(&mut self, name: &'a str, src: Slot, code: &mut Vec<Step>) -> Option<()> {
        if src.kind == Kind::Text
            && !matches!(
                self.extra.sources[src.index],
                Text::Lines(_) | Text::Selected(_)
            )
        {
            return None;
        }
        let arrays = &mut self.extra.arrays;
        let id = if let Some(pos) = arrays.iter().position(|(n, _)| *n == name) {
            pos
        } else {
            if !name.is_empty() {
                if let Bindings::Values(env) = self.bindings {
                    if !matches!(env.get(name)?, Data::Val(v) if v.as_array().is_some_and(Vec::is_empty))
                    {
                        return None;
                    }
                }
            }
            let cap = self.input.len().min(self.budget);
            let out = match src.kind {
                Kind::Text => Output::Lines(Vec::with_capacity(cap)),
                Kind::Int => Output::Int(Vec::with_capacity(cap)),
                Kind::Bool => Output::Bool(Vec::with_capacity(cap)),
            };
            arrays.push((name, out));
            arrays.len() - 1
        };
        code.push(Step::Extra(Action::Append(id, src)));
        Some(())
    }
}
