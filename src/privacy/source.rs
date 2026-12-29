// Classification is deliberately narrower than a parser. A source extension
// allows bounded replacement of a literal, never bypassing a hard denial.
use super::{file, strict, Blocked, Origin, EMAIL_PATTERN, LABEL};
use anyhow::Result;
use regex::{Match, Regex};
use std::{ops::Range, sync::LazyLock};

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
static IDENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[a-zA-Z_]\w*(?:\.[a-zA-Z_]\w*)*|\w+\[\d+:\])[ \t]*(?:$|[;,)}])").unwrap()
});
static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:(?:&(?:'static[ \t]+)?str|String|str|string)[ \t]*=[ \t]*|=[ \t]*)?",
        r#"("(?:[^"\\\r\n]|\\[^\r\n])*"|'(?:[^'\\\r\n]|\\[^\r\n])*')"#
    ))
    .unwrap()
});

pub(super) fn origin(path: &str) -> Origin {
    match path.rsplit_once('.').map(|p| p.1) {
        Some("rs" | "ts" | "go" | "py") => Origin::Source,
        _ => Origin::External,
    }
}

// Hits arrive in order, so track docstrings without rescanning the file.
pub(super) struct Context<'a> {
    text: &'a str,
    origin: Origin,
    scanned: usize,
    docstring: Option<&'static str>,
}
impl<'a> Context<'a> {
    pub fn new(text: &'a str, origin: Origin) -> Self {
        Self {
            text,
            origin,
            scanned: 0,
            docstring: None,
        }
    }

    pub fn declaration(&mut self, hit: Match<'_>) -> bool {
        let code = match self.origin {
            Origin::Released => true,
            Origin::External => false,
            Origin::Source => !self.prose(hit.start()),
        };
        declaration(self.text, hit, code)
    }

    // Err toward prose. An address in code can look like a line comment, and
    // the cost is a refused file, never a disclosed value.
    fn prose(&mut self, at: usize) -> bool {
        while let Some((i, quote)) = match self.docstring {
            Some(q) => self.text[self.scanned..at].find(q).map(|i| (i, q)),
            None => ["\"\"\"", "'''"]
                .into_iter()
                .filter_map(|q| self.text[self.scanned..at].find(q).map(|i| (i, q)))
                .min(),
        } {
            self.scanned += i + quote.len();
            self.docstring = match self.docstring {
                Some(_) => None,
                None => Some(quote),
            };
        }
        // Resume here for the next hit. A delimiter can straddle this one.
        let resume = self.text.floor_char_boundary(at.saturating_sub(2));
        self.scanned = self.scanned.max(resume);
        let window = self.text.ceil_char_boundary(at.saturating_sub(4096));
        let Some(line) = self.text[window..at]
            .rfind(['\n', '\r'])
            .map(|i| &self.text[window + i + 1..at])
            .or((window == 0).then(|| &self.text[..at]))
        else {
            return true; // too long to tell
        };
        let start = line.trim_start();
        self.docstring.is_some()
            || line.contains("//")
            || line.contains("/*")
            || line.contains(" #")
            || start.starts_with("* ")
            || (start.starts_with('#') && !start.starts_with("#["))
    }
}

fn declaration(s: &str, hit: Match<'_>, code: bool) -> bool {
    let rest = &s[hit.end()..];
    let colon = hit.as_str().ends_with(':');
    if (colon
        && rest.starts_with(':')
        && rest
            .as_bytes()
            .get(1)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'*'))
        || (!colon && rest.starts_with('>') && s[..hit.start()].ends_with("::"))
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
    if colon && TYPE.is_match(rhs) {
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
    if hit.as_str().contains('?') && !quoted {
        return true; // optional member with a type
    }
    let start = prefix.trim_start();
    // Placeholders used to construct dotted module names have no literal value.
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"^f['"](?:%s|\{[a-zA-Z_]\w*\})(?:\.(?:%s|\{[a-zA-Z_]\w*\}|__\w+__))*['"](?:\s*%\s*\()?$"#
    ).unwrap()
    });
    if FORMAT.is_match(rhs) {
        return true;
    }
    if let Some((signature, _)) = rhs.split_once("=>") {
        if signature.starts_with('(')
            && signature.contains(')')
            && !rhs.contains(['"', '\'', '\x60'])
        {
            return true;
        }
    }
    if start.starts_with("readonly ") && colon && rhs.ends_with("Token") && IDENT.is_match(rhs) {
        return true;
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
    if rhs == "iota"
        || (hit.as_str().starts_with("TOKEN")
            && !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_uppercase())
            && rhs.parse::<u16>().is_ok())
    {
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
    (binding || rhs.contains('[') || prefix.ends_with('(')) && IDENT.is_match(rhs)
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
        || origin(path) != Origin::Source
        || raw.contains('\x1b')
        || raw.contains("\\u00")
        || !error
            .downcast_ref::<Blocked>()
            .is_some_and(|b| matches!(b.category, "literalCredential" | "personalData"))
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
    let mut spans: Vec<Range<usize>> = Vec::new();
    let mut literals = Vec::new();
    let mut start = 0;
    let mut context = Context::new(&raw, Origin::Source);
    for hit in LABEL.find_iter(&raw) {
        if hit.start() < start || context.declaration(hit) {
            continue;
        }
        let rest = raw[hit.end()..].trim_start_matches([' ', '\t']);
        let value = raw.len() - rest.len();
        let contact = hit.as_str().to_ascii_lowercase().contains("mail");
        if let Some(email) = emails.iter().find(|e| contact && e.start == value) {
            start = email.end;
            spans.push(hit.start()..start);
            continue;
        }
        let Some(literal) = LITERAL.captures(rest).and_then(|m| m.get(1)) else {
            return Err(error);
        };
        // A second, unlabelled copy in the same file must not survive.
        // Bound comparisons in case the source has many assignments.
        if literals.len() >= 32 {
            return Err(error);
        }
        literals.push(&rest[literal.start() + 1..literal.end() - 1]);
        let suffix = rest[literal.end()..].trim_start_matches([' ', '\t']);
        if !suffix.is_empty() && !suffix.starts_with([';', ',', ')', '}', '\r', '\n']) {
            return Err(error);
        }
        start = value + literal.end();
        spans.push(hit.start()..start);
    }
    spans.extend(emails);
    spans.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut cleaned = String::new();
    let mut hidden = Vec::new();
    let mut end = 0;
    for span in spans {
        if span.end <= end {
            continue; // inside a hidden value
        }
        if span.start < end {
            return Err(error);
        }
        cleaned.push_str(&raw[end..span.start]);
        let at = cleaned.len();
        cleaned.push_str("[redacted]");
        hidden.push(at..cleaned.len());
        end = span.end;
    }
    cleaned.push_str(&raw[end..]);
    if literals
        .iter()
        .any(|value| !value.is_empty() && cleaned.contains(value))
    {
        return Err(error);
    }
    file(path, &cleaned)?;
    Ok(View {
        text: cleaned,
        hidden,
    })
}
