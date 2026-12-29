// A while loop reevaluates its condition before charging each body iteration.
// Only scalar writes are planned, so captured arrays cannot change in the loop.
use super::{execute, Bindings, Input, Plan, Step};
use crate::{
    rows::Column,
    runtime::{Data, Frame},
    syntax::{Expr, Stmt, Ty},
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

struct Condition<'a> {
    plan: Plan<'a>,
    test: Vec<Step>,
    result: usize,
    body: Vec<Step>,
}

impl<'a> Plan<'a> {
    pub(super) fn ints(&self, expr: &Expr) -> Option<&'a [i64]> {
        let Expr::Var(name) = expr else { return None };
        match self.bindings {
            Bindings::Types(types) => (types.get(name.as_str())? == &Ty::Int.list()).then_some(&[]),
            Bindings::Values(env) => {
                let Data::Packed(xs) = env.get(name)? else {
                    return None;
                };
                let Column::Int(xs) = xs.as_ref() else {
                    return None;
                };
                Some(xs)
            }
        }
    }
}

impl<'a> Condition<'a> {
    fn lower(condition: &'a Expr, statements: &'a [Stmt], bindings: Bindings<'a>) -> Option<Self> {
        let mut plan = Plan::new("", Input::While, bindings, 0);
        let mut test = Vec::new();
        // The caller attaches the while statement's line to condition errors.
        let result = plan.expr(condition, &mut test, 0)?.index;
        let body = plan.block(statements)?;
        Some(Self {
            plan,
            test,
            result,
            body,
        })
    }

    fn run(&mut self, remaining: &mut usize) -> Result<()> {
        let p = &mut self.plan;
        loop {
            execute(&self.test, &mut p.slots, &mut p.extra, 0)?;
            if p.slots[self.result] == 0 {
                return Ok(());
            }
            *remaining = remaining
                .checked_sub(1)
                .context("task iteration budget exhausted")?;
            execute(&self.body, &mut p.slots, &mut p.extra, 0)?;
        }
    }
}

pub(crate) fn while_mode(test: &Expr, body: &[Stmt], names: &BTreeMap<String, Ty>) -> &'static str {
    if Condition::lower(test, body, Bindings::Types(names)).is_some() {
        "specialized"
    } else {
        "interpreted"
    }
}

pub(crate) fn try_while(
    test: &Expr,
    body: &[Stmt],
    env: &mut Frame,
    remaining: &mut usize,
) -> Option<Result<()>> {
    let mut loop_plan = Condition::lower(test, body, Bindings::Values(env))?;
    if let Err(e) = loop_plan.run(remaining) {
        return Some(Err(e));
    }
    let mut writes = Vec::with_capacity(loop_plan.plan.changed.len());
    loop_plan.plan.scalar_writes(env, &mut writes);
    drop(loop_plan);
    for (index, value) in writes {
        env.store(index, value);
    }
    Some(Ok(()))
}
