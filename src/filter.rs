// Resolve simple, pure predicates once before entering an interpreted
// comprehension. All other expressions use normal short-circuit evaluation.
use crate::{runtime::Data, syntax::Expr};
use std::collections::HashMap;

type Predicate<'a> = Box<dyn Fn(usize) -> bool + 'a>;

pub fn predicate<'a>(
    expr: &'a Expr,
    name: &str,
    values: &'a Data,
    env: &HashMap<String, Data>,
) -> Option<Predicate<'a>> {
    use Expr::*;
    match expr {
        Not(x) => {
            let f = predicate(x, name, values, env)?;
            Some(Box::new(move |i| !f(i)))
        }
        Binary(op, l, r) if matches!(op.as_str(), "and" | "or") => {
            let a = predicate(l, name, values, env)?;
            let b = predicate(r, name, values, env)?;
            if op == "and" {
                Some(Box::new(move |i| a(i) && b(i)))
            } else {
                Some(Box::new(move |i| a(i) || b(i)))
            }
        }
        Binary(op, l, r) => match values {
            Data::Array(v) if matches!(l.as_ref(),Var(n) if n==name) => {
                let rhs = match r.as_ref() {
                    Num(f) => *f,
                    Var(n) if n != name => env.get(n)?.float(),
                    _ => return None,
                };
                compare(op, move |i| v[i], rhs)
            }
            Data::Table(rows) => {
                let Field(obj, key) = l.as_ref() else {
                    return None;
                };
                if !matches!(obj.as_ref(),Var(n) if n==name) {
                    return None;
                }
                let column = rows.column(key);
                match r.as_ref() {
                    Str(text) => compare(
                        op,
                        move |i| rows.cell(i, column).as_str().unwrap(),
                        text.as_str(),
                    ),
                    Int(n) => compare(op, move |i| rows.cell(i, column).as_i64().unwrap(), *n),
                    Num(n) => compare(op, move |i| rows.cell(i, column).as_f64().unwrap(), *n),
                    Bool(b) => compare(op, move |i| rows.cell(i, column).as_bool().unwrap(), *b),
                    _ => None,
                }
            }
            _ => None,
        },
        Field(obj, key) if matches!(obj.as_ref(),Var(n) if n==name) => {
            let Data::Table(rows) = values else {
                return None;
            };
            let column = rows.column(key);
            Some(Box::new(move |i| rows.cell(i, column).as_bool().unwrap()))
        }
        _ => None,
    }
}

fn compare<'a, T: PartialOrd + 'a>(
    op: &str,
    read: impl Fn(usize) -> T + 'a,
    rhs: T,
) -> Option<Predicate<'a>> {
    Some(match op {
        "==" => Box::new(move |i| read(i) == rhs),
        "!=" => Box::new(move |i| read(i) != rhs),
        ">" => Box::new(move |i| read(i) > rhs),
        "<" => Box::new(move |i| read(i) < rhs),
        ">=" => Box::new(move |i| read(i) >= rhs),
        "<=" => Box::new(move |i| read(i) <= rhs),
        _ => return None,
    })
}
