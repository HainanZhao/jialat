//! Machine-readable checker errors. Keep the original message for CLI clients.
use crate::{privacy, syntax::Ty};
use anyhow::Error;
use serde_json::{json, Value};
use std::fmt;

#[derive(Debug)]
struct Line(usize);
impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}", self.0)
    }
}

pub fn at(error: Error, line: usize) -> Error {
    if error.is::<Line>() {
        error
    } else {
        error.context(Line(line))
    }
}

#[derive(Debug)]
struct Issue {
    code: &'static str,
    message: String,
    types: Option<(String, String)>,
    suggestion: Option<String>,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Issue {}

pub fn mismatch(expected: &Ty, actual: &Ty) -> Error {
    let suggestion = match (expected, actual) {
        (t, Ty::Optional(inner)) if t == inner.as_ref() => {
            Some("Check for null or use ?? with a fallback of the expected type.")
        }
        (Ty::String, Ty::Bool | Ty::Int | Ty::Float) => {
            Some(r#"Use string interpolation, for example "{value}"."#)
        }
        (_, Ty::Json) => Some("Decode Json into the expected type before using it."),
        _ => None,
    };
    let (expected, actual) = (expected.name(), actual.name());
    Error::new(Issue {
        code: "TYPE_MISMATCH",
        message: format!("expected {expected}, got {actual}"),
        types: Some((expected, actual)),
        suggestion: suggestion.map(str::to_owned),
    })
}

// One missing, extra, substituted or transposed ASCII identifier character.
// Do not guess between multiple matches or repeat arbitrary source text.
fn nearby(a: &[u8], b: &[u8]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    match (a, b) {
        ([x, y, rest @ ..], [u, v, tail @ ..]) if x == v && y == u && rest == tail => true,
        ([_, rest @ ..], other) if rest == other => true,
        (other, [_, rest @ ..]) if rest == other => true,
        ([_, rest @ ..], [_, tail @ ..]) => rest == tail,
        _ => false,
    }
}

pub fn unknown<'a>(name: &str, names: impl Iterator<Item = &'a String>) -> Error {
    let mut matches = names.filter(|candidate| {
        candidate.len() <= 64
            && candidate.is_ascii()
            && nearby(name.as_bytes(), candidate.as_bytes())
    });
    let suggestion = match (matches.next(), matches.next()) {
        (Some(candidate), None) if privacy::path(candidate).is_ok() => {
            Some(format!("Did you mean {candidate}?"))
        }
        _ => None,
    };
    Error::new(Issue {
        code: "UNKNOWN_BINDING",
        message: format!("unknown binding '{name}'"),
        types: None,
        suggestion,
    })
}

pub fn type_limit() -> Error {
    Error::new(Issue {
        code: "TYPE_LIMIT",
        message: "type nesting or expanded size exceeds limit".into(),
        types: None,
        suggestion: Some("Use a named record or reduce the nesting of the result.".into()),
    })
}

#[derive(Debug)]
pub struct EnsureFailed(pub usize);

impl fmt::Display for EnsureFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ensure condition failed")
    }
}
impl std::error::Error for EnsureFailed {}

pub fn enrich(out: &mut Value, phase: &str, err: &Error) {
    if let Some(failure) = err.downcast_ref::<EnsureFailed>() {
        out["code"] = json!("ENSURE_FAILED");
        out["line"] = json!(failure.0);
        return;
    }
    if err.is::<crate::control::preview::OutputExists>() {
        out["code"] = json!("OUTPUT_EXISTS");
        out["beforeStep"] = json!(true);
        return;
    }
    let code = match phase {
        "parse" => "SYNTAX_ERROR",
        "check" => "CHECK_FAILED",
        _ => return,
    };
    out["code"] = json!(code);
    if let Some(pos) = err.downcast_ref::<Line>() {
        out["line"] = json!(pos.0);
    }
    let Some(issue) = err.downcast_ref::<Issue>() else {
        return;
    };
    out["code"] = json!(issue.code);
    if let Some((expected, actual)) = &issue.types {
        out["expected"] = json!(expected);
        out["actual"] = json!(actual);
    }
    if let Some(hint) = &issue.suggestion {
        if privacy::text(hint).is_ok() {
            out["suggestion"] = json!(hint);
        }
    }
}
