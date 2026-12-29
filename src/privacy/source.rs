// Classification is deliberately narrower than a parser. A source extension
// allows bounded replacement of a literal, never bypassing a hard denial.
use super::{strict, text, Blocked, LABEL};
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

pub(super) fn declaration(s: &str, hit: Match<'_>) -> bool {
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
    if colon && TYPE.is_match(rhs) || CALL.is_match(rhs) && !rhs.contains(['"', '\'', '\x60']) {
        return true;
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
    let code = prefix.ends_with("let ")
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
            && (code || tail.contains(" if "))
        {
            return true;
        }
    }
    (code || rhs.contains('[') || prefix.ends_with('(')) && IDENT.is_match(rhs)
}

pub struct View {
    pub text: String,
    pub hidden: Vec<Range<usize>>,
}

pub fn screen(path: &str, raw: String) -> Result<View> {
    let error = match text(&raw) {
        Ok(()) => {
            return Ok(View {
                text: raw,
                hidden: vec![],
            })
        }
        Err(e) => e,
    };
    if strict()
        || !matches!(
            path.rsplit_once('.').map(|p| p.1),
            Some("rs" | "ts" | "go" | "py")
        )
        || raw.contains('\x1b')
        || raw.contains("\\u00")
        || !error
            .downcast_ref::<Blocked>()
            .is_some_and(|b| b.category == "literalCredential")
    {
        return Err(error);
    }
    let mut cleaned = String::new();
    let mut hidden = Vec::new();
    let mut literals = Vec::new();
    let mut start = 0;
    for hit in LABEL.find_iter(&raw) {
        if hit.start() < start || declaration(&raw, hit) {
            continue;
        }
        let rest = raw[hit.end()..].trim_start_matches([' ', '\t']);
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
        cleaned.push_str(&raw[start..hit.start()]);
        let at = cleaned.len();
        cleaned.push_str("[redacted]");
        hidden.push(at..cleaned.len());
        start = raw.len() - rest.len() + literal.end();
    }
    cleaned.push_str(&raw[start..]);
    if literals
        .iter()
        .any(|value| !value.is_empty() && cleaned.contains(value))
    {
        return Err(error);
    }
    text(&cleaned)?;
    Ok(View {
        text: cleaned,
        hidden,
    })
}
