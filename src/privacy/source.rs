// File classification is independent of syntax. Check each input before
// assigning its origin to any runtime values.
use super::{file, strict, Blocked, Origin, EMAIL_PATTERN};
use anyhow::Result;
use regex::{Match, Regex};
use std::{collections::BTreeMap, ops::Range, rc::Rc, sync::LazyLock};

pub fn is_source(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    !strict()
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "rs" | "py"
                | "pyi"
                | "pyw"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "mts"
                | "cts"
                | "go"
                | "java"
                | "kt"
                | "kts"
                | "scala"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "cxx"
                | "hh"
                | "hpp"
                | "hxx"
                | "cs"
                | "rb"
                | "php"
                | "swift"
                | "m"
                | "mm"
                | "dart"
                | "lua"
                | "ex"
                | "exs"
                | "hs"
                | "jlt"
        )
}

// Travel with the value, never its spelling. A uniform collection (such
// as lines from one document) needs just the scalar tag.
#[derive(Clone, Default, PartialEq)]
pub enum Trace {
    #[default]
    Plain,
    Literal,
    // Formatting built solely from literals can still accompany source.
    // It must pass the normal output check when returned on its own.
    LiteralExpression,
    Source,
    Items(Rc<Vec<Trace>>),
    Fields(Rc<BTreeMap<String, Trace>>),
    // A dynamic map key can come from a different input than its value.
    Map(Rc<BTreeMap<String, (bool, Trace)>>),
}

impl Trace {
    pub fn path(path: &str) -> Self {
        if is_source(path) {
            Self::Source
        } else {
            Self::Plain
        }
    }
    pub fn field(&self, key: &str) -> &Self {
        match self {
            Self::Fields(fields) => fields.get(key).unwrap_or(&Self::Plain),
            Self::Map(entries) => entries.get(key).map_or(&Self::Plain, |(_, t)| t),
            Self::Items(_) => &Self::Plain,
            t => t,
        }
    }
    pub fn source_key(&self, key: &str) -> bool {
        !strict()
            && match self {
                Self::Source => true,
                Self::Map(entries) => entries.get(key).is_some_and(|(source, _)| *source),
                _ => false,
            }
    }
    pub fn index(&self, i: usize) -> &Self {
        match self {
            Self::Items(rows) => rows.get(i).unwrap_or(&Self::Plain),
            Self::Fields(_) | Self::Map(_) => &Self::Plain,
            t => t,
        }
    }
    pub fn fields(mut fields: BTreeMap<String, Self>) -> Self {
        fields.retain(|_, t| *t != Self::Plain);
        if fields.is_empty() {
            Self::Plain
        } else {
            Self::Fields(Rc::new(fields))
        }
    }
    pub fn items(rows: Vec<Self>) -> Self {
        match rows.first() {
            None => Self::Plain,
            Some(t @ (Self::Plain | Self::Source | Self::Literal | Self::LiteralExpression))
                if rows.iter().all(|r| r == t) =>
            {
                t.clone()
            }
            _ => Self::Items(Rc::new(rows)),
        }
    }
    pub fn select(&self, indices: impl IntoIterator<Item = usize>) -> Self {
        match self {
            Self::Items(rows) => {
                Self::items(indices.into_iter().map(|i| rows[i].clone()).collect())
            }
            t => t.clone(),
        }
    }
    pub fn push(&mut self, len: usize, next: Self) {
        if len == 0 && !matches!(next, Self::Items(_) | Self::Fields(_) | Self::Map(_)) {
            *self = next;
        } else if let Self::Items(rows) = self {
            Rc::make_mut(rows).push(next);
        } else if *self != next {
            let mut rows = vec![self.clone(); len];
            rows.push(next);
            *self = Self::Items(Rc::new(rows));
        }
    }
    // Literal separators are neutral. A newly constructed string needs
    // actual source input, and a single external part breaks the chain.
    pub fn combine(parts: impl IntoIterator<Item = Self>) -> Self {
        let mut source = false;
        for part in parts {
            match part {
                Self::Source => source = true,
                Self::Literal | Self::LiteralExpression => (),
                _ => return Self::Plain,
            }
        }
        if source {
            Self::Source
        } else {
            Self::LiteralExpression
        }
    }
    pub fn trusted(&self) -> bool {
        !strict() && matches!(self, Self::Source | Self::Literal)
    }
    pub fn value(&self, v: &serde_json::Value) -> Result<()> {
        super::check_value(v, Origin::Released, self)
    }
    pub fn text(&self, s: &str) -> Result<()> {
        super::check(
            s,
            if self.trusted() {
                Origin::Source
            } else {
                Origin::Released
            },
        )
    }
    // Keep the second check over serialized JSON for all other strings.
    pub fn hide_checked(&self, value: &mut serde_json::Value) -> bool {
        use serde_json::Value;
        let mut changed = false;
        match value {
            Value::String(s) if self.trusted() => {
                *s = "[source]".into();
                changed = true;
            }
            Value::Array(xs) => {
                for (i, x) in xs.iter_mut().enumerate() {
                    changed |= self.index(i).hide_checked(x)
                }
            }
            Value::Object(obj) => {
                for (k, v) in obj.iter_mut() {
                    changed |= self.field(k).hide_checked(v)
                }
                if let Self::Map(entries) = self {
                    // Keep every value for the serialized check, including
                    // when a user key already has a placeholder's spelling.
                    let mut id = 0;
                    for (key, (source, _)) in entries.iter() {
                        if !source {
                            continue;
                        }
                        if let Some(v) = obj.remove(key) {
                            let name = loop {
                                id += 1;
                                let name = format!("[source {id}]");
                                if !obj.contains_key(&name) {
                                    break name;
                                }
                            };
                            obj.insert(name, v);
                            changed = true;
                        }
                    }
                }
            }
            _ => {}
        }
        changed
    }
}

static TYPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:&(?:'static[ \t]+)?(?:mut[ \t]+)?str|String|string|str|Token|tt|",
        r"bool|int|number|usize|u[0-9]+|Option<\w+>)[ \t]*(?:$|[,;)}|\]]|->)"
    ))
    .unwrap()
});
static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^[a-zA-Z_]\w*(?:(?:\.|::)[a-zA-Z_]\w*)*\(",
        r"[ \t]*(?:[\w.]+(?:[ \t]*,[ \t]*[\w.]+)*)?[ \t]*\)[ \t]*(?:$|[;,)}?+])"
    ))
    .unwrap()
});
// A pinned package version, such as tiktoken==0.14.0.
static PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^==[ \t]*[0-9]{1,4}(?:\.[0-9]{1,5}){1,3}[ \t]*(?:$|[\r\n"'`;,) ])"#).unwrap()
});
static IDENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[a-zA-Z_]\w*(?:\.[a-zA-Z_]\w*)*|\w+\[\d+:\])[ \t]*(?:$|[;,)}])").unwrap()
});

pub(super) fn origin(path: &str) -> Origin {
    if is_source(path) {
        Origin::Source
    } else {
        Origin::External
    }
}

// Non-source output can contain compiler diagnostics and package pins.
pub(super) fn declaration(s: &str, hit: Match<'_>, code: bool) -> bool {
    if PIN.is_match(&s[hit.end() - 1..]) {
        return true;
    }
    let rest = &s[hit.end()..];
    let colon = hit.as_str().ends_with(':');
    if code
        && ((colon
            && rest.starts_with(':')
            && rest
                .as_bytes()
                .get(1)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'*'))
            || (!colon && rest.starts_with('>') && s[..hit.start()].ends_with("::")))
    {
        return true; // Rust paths and match arms
    }
    let rhs = rest[..rest.floor_char_boundary(rest.len().min(1024))]
        .split(['\n', '\r'])
        .next()
        .unwrap_or("")
        .trim_start();
    let prefix = s[s.ceil_char_boundary(hit.start().saturating_sub(512))..hit.start()]
        .rsplit(['\n', '\r'])
        .next()
        .unwrap_or("");
    let rhs = if colon {
        rhs.strip_prefix('=').unwrap_or(rhs).trim_start()
    } else {
        rhs
    };
    let quoted = rhs.contains(['"', '\'', '\x60']);
    // Comparing two variables in code.
    if let Some(other) = rhs.strip_prefix('=').filter(|_| code && !colon) {
        if IDENT.is_match(other.trim_end_matches([':', '{', ' ']).trim_start()) {
            return true;
        }
    }
    if code && colon && TYPE.is_match(rhs) {
        return true;
    }
    if CALL.is_match(rhs) && !quoted {
        // Compilers quote source. Outside a source file accept only a method
        // or path call, since "word(1)" is a plausible password.
        let name = rhs.split('(').next().unwrap_or("");
        return code || name.contains('.') || name.contains("::");
    }
    if !code {
        return false;
    }
    if colon && hit.as_str().contains('?') && !quoted && !rhs.contains('=') {
        return true; // optional member with a type
    }
    let start = prefix.trim_start();
    if let Some((signature, _)) = rhs.split_once("=>") {
        if signature.starts_with('(')
            && signature.contains(')')
            && !rhs.contains(['"', '\'', '\x60'])
        {
            return true;
        }
    }
    if prefix.ends_with("type ")
        && (start.starts_with("type ") || start.starts_with("export type "))
        && rhs.contains('|')
    {
        return true;
    }
    if colon && rhs.is_empty() && start.starts_with("case ") && prefix.ends_with('.') {
        return true;
    }
    let binding = prefix.ends_with("let ")
        || prefix.ends_with("var ")
        || prefix.ends_with("const ")
        || prefix.ends_with("mut ")
        || prefix.ends_with('.')
        || (prefix.contains('.')
            && !prefix.contains(' ')
            && prefix
                .trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.'))
        || prefix.ends_with("type ")
        || start.starts_with("const ")
        || start.starts_with("export const ")
        || (colon && rest.starts_with('='));
    // A nested call on identifiers or a conditional expression is code.
    // Do not skip strings passed as arguments or appended to a call.
    if let Some((name, tail)) = rhs.split_once('(') {
        if IDENT.is_match(name)
            && tail.contains(')')
            && !tail.contains(['"', '\'', '\x60'])
            && (binding || tail.contains(" if "))
        {
            return true;
        }
    }
    (binding || rhs.contains('[') || prefix.ends_with('(') || prefix.ends_with(", "))
        && IDENT.is_match(rhs)
}

pub struct View {
    pub text: String,
    pub hidden: Vec<Range<usize>>,
}

pub fn screen(path: &str, raw: String) -> Result<View> {
    let error = match file(path, &raw) {
        Ok(()) => {
            return Ok(View {
                text: raw,
                hidden: vec![],
            })
        }
        Err(e) => e,
    };
    if strict()
        || raw.contains('\x1b')
        || raw.contains("\\u00")
        || !error
            .downcast_ref::<Blocked>()
            .is_some_and(|b| b.category == "personalData")
    {
        return Err(error);
    }
    // Known credential formats were ruled out on the original text above, so
    // hiding a span here cannot remove the evidence for a hard denial.
    let emails: Vec<_> = if raw.contains('@') {
        EMAIL_PATTERN.find_iter(&raw).map(|m| m.range()).collect()
    } else {
        vec![]
    };
    // In documents and configuration, hide only an address written as
    // "Name <address>". Text beside any other address could be its password.
    let bracketed =
        |e: &Range<usize>| raw[..e.start].ends_with('<') && raw[e.end..].starts_with('>');
    if emails.is_empty() || (!is_source(path) && !emails.iter().all(bracketed)) {
        return Err(error);
    }
    let mut cleaned = String::new();
    let mut hidden = Vec::new();
    let mut end = 0;
    for span in emails {
        cleaned.push_str(&raw[end..span.start]);
        let at = cleaned.len();
        cleaned.push_str("[redacted]");
        hidden.push(at..cleaned.len());
        end = span.end;
    }
    cleaned.push_str(&raw[end..]);
    file(path, &cleaned)?;
    Ok(View {
        text: cleaned,
        hidden,
    })
}
