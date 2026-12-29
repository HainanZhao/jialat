// A secret is often stored as data about a name: {"name":"DB_PASSWORD",
// "value":"..."}, a Kubernetes env entry, an XML element or a table column.
// The label is then not next to the secret, so LABEL cannot see it.
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

// Names that hold credentials. Contact details have their own patterns.
const NAMES: &str = concat!(
    r"(?:password|passwd|passphrase|pwd|secret|token|api[_ .-]?key|",
    r"access[_ .-]?key(?:[_ .-]?id)?|private[_ .-]?key|secret[_ .-]?key|authorization|cookie|",
    r"session[_ .-]?id|connection[_ .-]?string|database[_ .-]?url)"
);
const NAME_KEY: &str = r"(?:name|key|field|param|parameter|variable|property|setting)";
const QUOTE: &str = r#"[\\"']*"#;
// How far apart the two halves of one entry can be.
const SPAN: usize = 512;

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i-u){NAMES}$")).unwrap());
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i-u){NAME_KEY}{QUOTE}[ \t]*[:=][ \t]*{QUOTE}[\w./: -]{{0,128}}?{NAMES}{QUOTE}[ \t]*(?:$|[,;}})/>\r\n]|[ \t][a-z])"
    ))
    .unwrap()
});
static VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i-u)value{QUOTE}[ \t]*[:=][ \t]*")).unwrap());
static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[{}]|(?:^|\n)[ \t]*-[ \t]").unwrap());
static ELEMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)<[\w:.-]*{NAMES}(?:[ \t\r\n][^<>]*)?>\s*(?:<!\[CDATA\[\s*)?([^<>]*[^<>\s])[^<>]*(?:\]\]>\s*)?</"
    ))
    .unwrap()
});
static ELEMENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)<[\w:.-]*{NAME_KEY}>\s*[\w./: -]*{NAMES}\s*</[\w:.-]+>\s*<[\w:.-]*value>\s*([^<]*[^<\s])"
    ))
    .unwrap()
});
static CELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?im-u)(?:^|[,;|\t])[ "']*[\w. -]*{NAMES}[ "']*(?:[,;|\t]|\r?$)"#
    ))
    .unwrap()
});

// A reference names a secret without containing it.
fn reference(s: &str) -> bool {
    let inner = s
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| s.strip_prefix("$(").and_then(|s| s.strip_suffix(')')))
        .or_else(|| s.strip_prefix('$'));
    inner
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

fn literal(s: &str) -> bool {
    let s = s.trim();
    !(s.is_empty()
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "null" | "none" | "nil" | "true" | "false" | "~" | "undefined"
        )
        || reference(s))
}

// Read the value after its label. Code needs a quoted literal, because a bare
// word there is an identifier.
fn assigned(rest: &str, code: bool) -> bool {
    let line = rest.split(['\n', '\r']).next().unwrap_or("");
    let body = line.trim_start_matches('\\');
    if let Some(quote) = body
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))
    {
        let text = &body[1..];
        let end = text.find(quote).unwrap_or(text.len());
        return literal(text[..end].trim_end_matches('\\'));
    }
    if code {
        return false;
    }
    let bare = body.trim();
    if matches!(bare, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
        return true; // YAML block text follows
    }
    let end = if reference(bare) {
        bare.len()
    } else {
        bare.find([',', '}']).unwrap_or(bare.len())
    };
    literal(&bare[..end])
}

fn entry(text: &str, code: bool) -> bool {
    NAMED.find_iter(text).any(|hit| {
        // The match can include one byte of the next token.
        let end = hit.end() - usize::from(!text[hit.start()..hit.end()].ends_with(['"', '\'']));
        let end = text.floor_char_boundary(end);
        let after = &text[end..text.floor_char_boundary((end + SPAN).min(text.len()))];
        if let Some(v) = VALUE.find(after) {
            if !ITEM.is_match(&after[..v.start()]) && assigned(&text[end + v.end()..], code) {
                return true;
            }
        }
        let from = text.ceil_char_boundary(hit.start().saturating_sub(SPAN));
        let before = &text[from..hit.start()];
        VALUE.find_iter(before).last().is_some_and(|v| {
            !ITEM.is_match(&before[v.end()..]) && assigned(&before[v.end()..], code)
        })
    })
}

fn cells(line: &str, by: char) -> Vec<&str> {
    let line = line.trim_end_matches('\r');
    let line = if by == '|' {
        line.trim().trim_matches('|')
    } else {
        line
    };
    line.split(by)
        .map(|c| c.trim().trim_matches(['"', '\'']))
        .collect()
}

// A mixed word is likely a secret even without a header that says so.
fn mixed(s: &str) -> bool {
    s.len() >= 6
        && !s.contains(char::is_whitespace)
        && s.bytes().any(|b| b.is_ascii_alphabetic())
        && s.bytes().any(|b| b.is_ascii_digit())
        && literal(s)
}

fn table(text: &str) -> bool {
    CELL.find_iter(text).any(|hit| {
        let start = text[..hit.start()].rfind('\n').map_or(0, |i| i + 1);
        // The match can begin with the line break's neighbour, never span one.
        let line = text[start..].split('\n').next().unwrap_or("");
        let Some(by) = ['\t', '|', ';', ',']
            .into_iter()
            .find(|c| line.contains(*c))
        else {
            return false;
        };
        let head = cells(line, by);
        if head.len() < 2 || head.len() > 256 {
            return false;
        }
        let secret = |c: &str| NAME.is_match(c);
        // One row that holds a name and its value.
        if head.windows(2).any(|w| secret(w[0]) && mixed(w[1])) {
            return true;
        }
        let label = |c: &&str| {
            !c.is_empty()
                && c.len() <= 40
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b' '))
        };
        // Only the first row of a table is its header.
        let above = text[..start].trim_end_matches('\n').rsplit('\n').next();
        if start > 1
            && !text[..start].ends_with("\n\n")
            && above.is_some_and(|l| cells(l, by).len() == head.len())
        {
            return false;
        }
        if !head.iter().all(label) {
            return false;
        }
        text[start + line.len()..]
            .split('\n')
            .skip(1)
            .filter(|l| {
                !l.bytes()
                    .all(|b| matches!(b, b'-' | b'+' | b'|' | b':' | b' ' | b'\r'))
            })
            .take(20)
            .map(|l| cells(l, by))
            .take_while(|row| row.len() == head.len())
            .any(|row| {
                head.iter()
                    .zip(&row)
                    .any(|(h, c)| secret(h) && !c.contains(' ') && literal(c))
            })
    }) || pairs(text)
}

// Rows under a name,value header can hold a short or plain-word secret.
fn pairs(text: &str) -> bool {
    let Some((head, rest)) = text.trim_start().split_once('\n') else {
        return false;
    };
    let Some(by) = ['\t', '|', ';', ',']
        .into_iter()
        .find(|c| head.contains(*c))
    else {
        return false;
    };
    let head = cells(head, by);
    let at = |names: &[&str]| {
        head.iter()
            .position(|c| names.contains(&c.to_ascii_lowercase().as_str()))
    };
    let (Some(name), Some(value)) = (
        at(&[
            "name",
            "key",
            "variable",
            "setting",
            "parameter",
            "property",
        ]),
        at(&["value"]),
    ) else {
        return false;
    };
    rest.lines().map(|l| cells(l, by)).any(|row| {
        row.get(name).is_some_and(|c| NAME.is_match(c))
            && row.get(value).is_some_and(|c| literal(c))
    })
}

pub(super) fn found(text: &str, code: bool) -> bool {
    entry(text, code)
        || text.contains("</")
            && (ELEMENT.captures_iter(text).any(|m| literal(&m[1]))
                || ELEMENTS.captures_iter(text).any(|m| literal(&m[1])))
        || !code && table(text)
}

pub(super) fn object(map: &Map<String, Value>) -> bool {
    let ends = |key: &str, names: &[&str]| {
        let key = key.to_ascii_lowercase();
        names.iter().any(|n| key.ends_with(n))
    };
    let named = map.iter().any(|(k, v)| {
        ends(
            k,
            &[
                "name",
                "key",
                "field",
                "param",
                "parameter",
                "variable",
                "property",
                "setting",
            ],
        ) && v.as_str().is_some_and(|s| NAME.is_match(s.trim()))
    });
    named
        && map.iter().any(|(k, v)| {
            ends(k, &["value"])
                && match v {
                    Value::String(s) => literal(s),
                    // A small number is a count, such as a token limit.
                    Value::Number(n) => n.to_string().len() >= 6,
                    _ => false,
                }
        })
}
