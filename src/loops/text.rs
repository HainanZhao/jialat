// Borrow text only for pure, completely recognized bodies. The caller holds
// the input snapshot for the entire loop. No fallback is possible after tick.
use crate::{
    rows::{Column, SelectedLines},
    runtime::{Data, Frame},
    syntax::{Expr, Statement, Stmt},
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::rc::Rc;

pub(super) enum Test {
    Contains,
    Prefix,
    Suffix,
    Equal,
    Different,
}

impl Test {
    fn matcher(self, needle: &str) -> impl Fn(Option<&str>) -> bool + '_ {
        // Prepare the literal searcher once for the entire input.
        let finder = matches!(self, Test::Contains).then(|| memchr::memmem::Finder::new(needle));
        move |text| match self {
            Test::Contains => {
                text.is_some_and(|s| finder.as_ref().unwrap().find(s.as_bytes()).is_some())
            }
            Test::Prefix => text.is_some_and(|s| s.starts_with(needle)),
            Test::Suffix => text.is_some_and(|s| s.ends_with(needle)),
            Test::Equal => text == Some(needle),
            Test::Different => text != Some(needle),
        }
    }
}

pub(super) enum Plan<'a> {
    Keep {
        test: Test,
        needle: &'a str,
        destination: &'a str,
    },
    Count {
        field: Option<&'a str>,
        test: Test,
        needle: &'a str,
        total: &'a str,
        add: i64,
        branch: usize,
        line: usize,
    },
    Group {
        key: &'a str,
        value: &'a str,
        totals: &'a str,
        default: i64,
        line: usize,
    },
}

fn var(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Var(n) if n.as_str() == name)
}
fn field<'a>(expr: &'a Expr, item: &str) -> Option<&'a str> {
    let Expr::Field(row, key) = expr else {
        return None;
    };
    var(row, item).then_some(key)
}
fn binary<'a>(expr: &'a Expr, operator: &str) -> Option<(&'a Expr, &'a Expr)> {
    let Expr::Binary(op, a, b) = expr else {
        return None;
    };
    (op == operator).then_some((a, b))
}

pub(super) fn plan<'a>(item: &str, body: &'a [Stmt]) -> Option<Plan<'a>> {
    use Expr::*;
    match body {
        [(branch, Statement::If(condition, yes, no))] if no.is_empty() => {
            let (test, subject, needle) = match condition {
                Method(handle, method, args) if handle == "text" => {
                    let [subject, Str(needle)] = args.as_slice() else {
                        return None;
                    };
                    let test = match method.as_str() {
                        "contains" => Test::Contains,
                        "startsWith" => Test::Prefix,
                        "endsWith" => Test::Suffix,
                        _ => return None,
                    };
                    (test, subject, needle)
                }
                Binary(op, a, b) if op == "==" || op == "!=" => {
                    let Str(needle) = b.as_ref() else { return None };
                    (
                        if op == "==" {
                            Test::Equal
                        } else {
                            Test::Different
                        },
                        a.as_ref(),
                        needle,
                    )
                }
                _ => return None,
            };
            let field = if var(subject, item) {
                None
            } else {
                Some(field(subject, item)?)
            };
            if let [(_, Statement::Push(destination, value))] = yes.as_slice() {
                if field.is_none() && var(value, item) {
                    return Some(Plan::Keep {
                        test,
                        needle,
                        destination,
                    });
                }
                return None;
            }
            let [(line, Statement::Set(total, update))] = yes.as_slice() else {
                return None;
            };
            let (old, Int(add)) = binary(update, "+")? else {
                return None;
            };
            if !var(old, total) {
                return None;
            }
            Some(Plan::Count {
                field,
                test,
                needle,
                total,
                add: *add,
                branch: *branch,
                line: *line,
            })
        }
        [(line, Statement::Put(totals, index, update))] => {
            let key = field(index, item)?;
            let (previous, weight) = binary(update, "+")?;
            let value = field(weight, item)?;
            let (Get(map, lookup), Int(default)) = binary(previous, "??")? else {
                return None;
            };
            if !var(map, totals) || field(lookup, item)? != key {
                return None;
            }
            Some(Plan::Group {
                key,
                value,
                totals,
                default: *default,
                line: *line,
            })
        }
        _ => None,
    }
}

fn tick(remaining: &mut usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(1)
        .context("task iteration budget exhausted")?;
    Ok(())
}

fn add(a: i64, b: i64, line: usize) -> Result<i64> {
    a.checked_add(b)
        .with_context(|| format!("line {line}: integer overflow or division by zero"))
}

impl Plan<'_> {
    pub(super) fn supports(&self, rows: &crate::rows::Rows) -> bool {
        match self {
            Self::Count {
                field: Some(key), ..
            } => matches!(rows.data(rows.column(key)), Column::Text(_)),
            Self::Group { key, value, .. } => {
                matches!(rows.data(rows.column(key)), Column::Text(_))
                    && matches!(rows.data(rows.column(value)), Column::Int(_))
            }
            _ => false,
        }
    }

    pub(super) fn run(
        self,
        data: &Data,
        env: &mut Frame,
        remaining: &mut usize,
    ) -> Option<Result<()>> {
        match self {
            Plan::Keep {
                test,
                needle,
                destination,
            } => {
                let out = env.get_mut(destination)?;
                if !matches!(out, Data::Val(v) if v.as_array().is_some_and(Vec::is_empty)) {
                    return None;
                }
                // This plan contains only a pure predicate and one push.
                // Never scan beyond the budget or retry a partially run body.
                if *remaining < data.len() {
                    *remaining = 0;
                    return Some(Err(anyhow::anyhow!("task iteration budget exhausted")));
                }
                let keep = test.matcher(needle);
                let selected = match data {
                    Data::Val(v) if v.is_array() => SelectedLines::select(v, None, keep),
                    Data::Selected(lines) => lines.filter(keep),
                    _ => return None,
                };
                *remaining -= data.len();
                *out = Data::Selected(Rc::new(selected));
                Some(Ok(()))
            }
            Plan::Count {
                field,
                test,
                needle,
                total,
                add: step,
                branch,
                line,
            } => {
                let Data::Val(current) = env.get_mut(total)? else {
                    return None;
                };
                let mut n = current.as_i64()?;
                let matches = test.matcher(needle);
                let mut visit = |text: Option<&str>| -> Result<()> {
                    tick(remaining)?;
                    if matches(text) {
                        n = add(n, step, line).with_context(|| format!("line {branch}"))?;
                    }
                    Ok(())
                };
                let done = match (data, field) {
                    (Data::Val(v), None) => {
                        v.as_array()?.iter().try_for_each(|v| visit(v.as_str()))
                    }
                    (Data::Selected(lines), None) => {
                        (0..lines.len()).try_for_each(|i| visit(lines.get(i).as_str()))
                    }
                    (Data::Table(rows), Some(key)) => {
                        let Column::Text(xs) = rows.data(rows.column(key)) else {
                            return None;
                        };
                        xs.iter().try_for_each(|s| visit(Some(s)))
                    }
                    _ => return None,
                };
                Some(done.map(|()| *current = Rc::new(n.into())))
            }
            Plan::Group {
                key,
                value,
                totals,
                default,
                line,
            } => {
                let Data::Table(rows) = data else { return None };
                let Column::Text(keys) = rows.data(rows.column(key)) else {
                    return None;
                };
                let Column::Int(weights) = rows.data(rows.column(value)) else {
                    return None;
                };
                let Data::Val(map) = env.get_mut(totals)? else {
                    return None;
                };
                if !map.is_object() {
                    return None;
                }
                if keys.is_empty() {
                    return Some(Ok(()));
                }
                if *remaining == 0 {
                    return Some(tick(remaining));
                }
                let entries = Rc::make_mut(map).as_object_mut().unwrap();
                Some(keys.iter().zip(weights).try_for_each(|(k, &weight)| {
                    tick(remaining)?;
                    if let Some(previous) = entries.get_mut(k) {
                        let base = previous.as_i64().unwrap_or(default);
                        *previous = Value::from(add(base, weight, line)?);
                    } else {
                        entries.insert(k.clone(), Value::from(add(default, weight, line)?));
                    }
                    Ok(())
                }))
            }
        }
    }
}
