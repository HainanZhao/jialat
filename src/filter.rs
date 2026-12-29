// Resolve simple, pure predicates once before entering an interpreted
// comprehension. All other expressions use normal short-circuit evaluation.
use crate::{rows::Column, runtime::Data, syntax::Expr};

pub(crate) type Predicate<'a> = Box<dyn Fn(usize) -> bool + 'a>;

pub fn predicate<'a>(
    expr: &'a Expr,
    name: &str,
    values: &'a Data,
    env: Option<&crate::runtime::Frame>,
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
            Data::Packed(data) if matches!(l.as_ref(),Var(n) if n.as_str()==name) => {
                match (data.as_ref(), r.as_ref()) {
                    (Column::Int(xs), Int(n)) => compare(op, move |i| xs[i], *n),
                    (Column::Bool(xs), Bool(b)) => compare(op, move |i| xs[i] != 0, *b),
                    _ => None,
                }
            }
            Data::Array(v) if matches!(l.as_ref(),Var(n) if n.as_str()==name) => {
                let rhs = match r.as_ref() {
                    Num(f) => *f,
                    Var(n) if n.as_str() != name => env?.get(n)?.float(),
                    _ => return None,
                };
                compare(op, move |i| v[i], rhs)
            }
            Data::Table(rows) => {
                let Field(obj, key) = l.as_ref() else {
                    return None;
                };
                if !matches!(obj.as_ref(),Var(n) if n.as_str()==name) {
                    return None;
                }
                match (rows.data(rows.column(key)), r.as_ref()) {
                    (Column::Text(v), Str(text)) => {
                        compare(op, move |i| v[i].as_str(), text.as_str())
                    }
                    (Column::Int(v), Int(n)) => compare(op, move |i| v[i], *n),
                    (Column::Float(v), Num(n)) => compare(op, move |i| v[i], *n),
                    (Column::Bool(v), Bool(b)) => compare(op, move |i| v[i] != 0, *b),
                    _ => None,
                }
            }
            _ => None,
        },
        Var(n) if n.as_str() == name => {
            let Data::Packed(column) = values else {
                return None;
            };
            let Column::Bool(xs) = column.as_ref() else {
                return None;
            };
            Some(Box::new(move |i| xs[i] != 0))
        }
        Field(obj, key) if matches!(obj.as_ref(),Var(n) if n.as_str()==name) => {
            let Data::Table(rows) = values else {
                return None;
            };
            let Column::Bool(values) = rows.data(rows.column(key)) else {
                return None;
            };
            Some(Box::new(move |i| values[i] != 0))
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
