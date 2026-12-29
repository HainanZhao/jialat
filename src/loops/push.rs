// A pure filter followed by one append can write the selected elements
// directly to a typed buffer. Other statements must use the evaluator.
use crate::{
    filter::{predicate, Predicate},
    rows::Column,
    runtime::{Data, Frame},
    syntax::{Expr, Statement, Stmt},
};
use anyhow::{bail, Context, Result};
use std::rc::Rc;

pub(super) struct Selection<'a> {
    dest: &'a str,
    keep: Predicate<'a>,
}

pub(super) fn plan<'a>(item: &str, body: &'a [Stmt], data: &'a Data) -> Option<Selection<'a>> {
    let [(_, Statement::If(test, yes, no))] = body else {
        return None;
    };
    let [(_, Statement::Push(dest, Expr::Var(value)))] = yes.as_slice() else {
        return None;
    };
    if !no.is_empty() || value.as_str() != item {
        return None;
    }
    Some(Selection {
        dest,
        keep: predicate(test, item, data, None)?,
    })
}

fn append<T: Copy>(out: &mut Vec<T>, input: &[T], keep: &dyn Fn(usize) -> bool) {
    out.reserve(input.len());
    for (i, v) in input.iter().enumerate() {
        if keep(i) {
            out.push(*v)
        }
    }
}

impl Selection<'_> {
    pub(super) fn run(
        self,
        data: &Data,
        env: &mut Frame,
        remaining: &mut usize,
    ) -> Option<Result<()>> {
        let out = env.get_mut(self.dest)?;
        let empty = matches!(out, Data::Val(v) if v.as_array().is_some_and(Vec::is_empty));
        if !empty
            && !matches!(
                (&*out, data),
                (Data::Val(_), Data::Val(_))
                    | (Data::Packed(_), Data::Packed(_))
                    | (Data::Array(_), Data::Array(_))
                    | (Data::Table(_), Data::Table(_))
            )
        {
            return None;
        }
        // Only infallible comparisons and a private local append are admitted.
        // There is no earlier observable effect or failure to hide.
        if *remaining < data.len() {
            *remaining = 0;
            return Some(Err(anyhow::anyhow!("task iteration budget exhausted")));
        }
        *remaining -= data.len();
        if empty {
            *out = match data {
                Data::Packed(col) => Data::Packed(Rc::new(col.empty_like())),
                Data::Array(_) => Data::Array(Rc::new(Vec::new())),
                Data::Val(_) => Data::Val(Rc::new(serde_json::Value::Array(Vec::new()))),
                Data::Table(rows) => Data::Table(Rc::new(rows.empty_like())),
                _ => unreachable!("planned filter storage"),
            };
        }
        Some(self.copy(out, data))
    }

    fn copy(self, out: &mut Data, data: &Data) -> Result<()> {
        let keep = &*self.keep;
        match (out, data) {
            (Data::Packed(dest), Data::Packed(src)) => match (Rc::make_mut(dest), src.as_ref()) {
                (Column::Int(d), Column::Int(s)) => append(d, s, keep),
                (Column::Bool(d), Column::Bool(s)) => append(d, s, keep),
                _ => bail!("incompatible filter storage"),
            },
            (Data::Array(dest), Data::Array(src)) => append(Rc::make_mut(dest), src, keep),
            (Data::Table(dest), Data::Table(src)) => {
                // Evaluate the filter once and copy each column in input
                // order. Each destination knows its exact additional length.
                let mut selected = Vec::with_capacity(src.len());
                selected.extend((0..src.len()).filter(|&i| keep(i)));
                if !selected.is_empty() {
                    Rc::make_mut(dest).append_rows(src, &selected);
                }
            }
            (Data::Val(dest), Data::Val(src)) => {
                let src = src.as_array().context("expected array")?;
                let dest = Rc::make_mut(dest)
                    .as_array_mut()
                    .context("expected array")?;
                let kept = src.iter().enumerate().filter(|(i, _)| keep(*i));
                dest.extend(kept.map(|(_, v)| v.clone()));
            }
            _ => bail!("incompatible filter storage"),
        }
        Ok(())
    }
}
