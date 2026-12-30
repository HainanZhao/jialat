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
    r"session[_ .-]?id|connection[_ .-]?string|database[_ .-]?url|",
    r"(?:db|sql|root|user|admin|login|smtp|mail|ftp|redis|mongo|pg|postgres)[_.-]?pass)",
    r"(?:[_.-](?:prod|production|live|stage|staging|dev|test|old|new|primary|[0-9]+))?"
);
const NAME_KEY: &str = r"(?:name|key|field|param|parameter|variable|property|setting)";
const QUOTE: &str = r#"[\\"']*"#;
// How far apart the two halves of one entry can be.
const SPAN: usize = 4096;

static ANY: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i-u){NAMES}")).unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i-u){NAMES}$")).unwrap());
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i-u){NAME_KEY}{QUOTE}[ \t]*[:=][ \t]*{QUOTE}[\w./: -]{{0,128}}?{NAMES}{QUOTE}[ \t]*(?:$|[,;}})/>\r\n]|[ \t][a-z])"
    ))
    .unwrap()
});
static VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i-u)value{QUOTE}[ \t]*[:=][ \t]*")).unwrap());
// A quoted name next to a quoted value: m["password"] = "...", set("token", "...").
static BESIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i){NAMES}\\*["'`]\s*(\]\s*=|=>|,)\s*\\*["'`]([^"'`\\\r\n]+)"#
    ))
    .unwrap()
});
// ENV DB_PASSWORD ..., setx DB_PASSWORD ..., or a two-column listing.
static SPACED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?im)^[ \t]*(?:[a-z]+[ \t]+)?[\w.-]*{NAMES}[ \t]+(\S+)[ \t]*\r?$"
    ))
    .unwrap()
});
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

// Whether text between two fields leaves the entry they would share. Braces
// must balance, and a list dash must not sit left of the entry's own fields.
fn separate(between: &str, column: usize) -> bool {
    let mut depth = 0i32;
    for b in between.bytes() {
        depth += i32::from(b == b'{') - i32::from(b == b'}');
        if depth < 0 {
            return true;
        }
    }
    depth != 0
        || between.split('\n').skip(1).any(|line| {
            let body = line.trim_start_matches([' ', '\t']);
            line.len() - body.len() < column && (body.starts_with("- ") || body == "-")
        })
}

fn entry(text: &str, code: bool) -> bool {
    NAMED.find_iter(text).any(|hit| {
        // The match can include one byte of the next token.
        let end = hit.end() - usize::from(!hit.as_str().ends_with(['"', '\'']));
        let end = text.floor_char_boundary(end);
        let line = text[..hit.start()].rfind('\n').map_or(0, |i| i + 1);
        let column = hit.start() - line;
        let after = &text[end..text.floor_char_boundary((end + SPAN).min(text.len()))];
        if VALUE.find_iter(after).any(|v| {
            !separate(&after[..v.start()], column) && assigned(&text[end + v.end()..], code)
        }) {
            return true;
        }
        let from = text.ceil_char_boundary(hit.start().saturating_sub(SPAN));
        let before = &text[from..hit.start()];
        VALUE
            .find_iter(before)
            .any(|v| !separate(&before[v.end()..], column) && assigned(&before[v.end()..], code))
    })
}

#[derive(Default)]
struct Fields {
    named: bool,
    populated: bool,
}

impl Fields {
    fn add(&mut self, key: &str, value: &str) -> bool {
        if NAME_KEYS.iter().any(|k| key.eq_ignore_ascii_case(k)) {
            self.named |= NAME.is_match(value.trim());
        } else if key.eq_ignore_ascii_case("value") {
            self.populated |= literal(value);
        }
        self.named && self.populated
    }
}

// Config fields can be separated by arbitrarily long comments or metadata.
// Keep only the current entry at each indentation level. A new list item
// starts another entry even when the indentation has not changed.
fn config(text: &str) -> bool {
    let mut levels: Vec<(usize, Fields)> = Vec::new();
    for line in text.lines() {
        let body = line.trim_start();
        if body.is_empty() || body.starts_with('#') || body.starts_with("//") {
            continue;
        }
        let mut words = body.splitn(2, char::is_whitespace);
        if words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("ENV") || w.eq_ignore_ascii_case("setx"))
        {
            if let Some((name, rest)) = words
                .next()
                .and_then(|s| s.trim_start().split_once(char::is_whitespace))
            {
                if NAME.is_match(name) && assigned(rest.trim_start(), false) {
                    return true;
                }
            }
        }
        let indent = line.len() - body.len();
        let item = body.strip_prefix("- ").map(str::trim_start);
        while levels
            .last()
            .is_some_and(|(n, _)| *n > indent || (*n == indent && item.is_some()))
        {
            levels.pop();
        }
        let body = item.unwrap_or(body);
        let column = line.len() - body.len();
        let Some((key, raw)) = body.split_once([':', '=']) else {
            levels.clear();
            continue;
        };
        let key = key.trim().trim_matches(['"', '\'']);
        let raw = raw.trim_start();
        let value =
            if let Some(quote) = raw.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) {
                raw[1..].split(quote).next().unwrap_or("")
            } else {
                raw.split('#').next().unwrap_or("").trim_end()
            };
        if !levels.last().is_some_and(|(n, _)| *n == column) {
            levels.push((column, Fields::default()));
        }
        if levels.last_mut().unwrap().1.add(key, value) {
            return true;
        }
    }
    false
}

// Match fields within one XML parent in either order. Skip comments and
// keep CDATA as text. No entity resolution or external document access.
fn xml(text: &str) -> bool {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)<!\[CDATA\[.*?\]\]>|<!--.*?-->|<(/?)([a-zA-Z_][\w:.-]*)(?:\s[^<>]*)?/?>")
            .unwrap()
    });
    let mut stack = vec![(0, Fields::default())];
    for tag in TAG.captures_iter(text) {
        let Some(name) = tag.get(2) else { continue };
        let span = tag.get(0).unwrap();
        if tag[1].is_empty() {
            if !span.as_str().ends_with("/>") {
                if stack.len() > 128 {
                    return true;
                }
                stack.push((span.end(), Fields::default()));
            }
        } else if stack.len() > 1 {
            let (start, _) = stack.pop().unwrap();
            let value = text[start..span.start()].trim();
            let value = value
                .strip_prefix("<![CDATA[")
                .and_then(|v| v.strip_suffix("]]>"))
                .unwrap_or(value);
            let key = name.as_str().rsplit(':').next().unwrap();
            if stack.last_mut().unwrap().1.add(key, value) {
                return true;
            }
        }
    }
    false
}

fn beside(text: &str) -> bool {
    BESIDE.captures_iter(text).any(|m| {
        if m[1].starts_with(']') {
            literal(&m[2])
        } else {
            mixed(&m[2])
        }
    })
}

// Delimiters inside quoted CSV cells do not advance the column. A doubled
// quote toggles twice and stays inside the same quoted cell.
fn delimited(text: &str, by: char, split: char) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut start = true;
    text.split(move |c: char| {
        if c == '"' && (quoted || start) {
            quoted = !quoted;
            start = !quoted;
        } else if !quoted {
            start = c == by || c == '\n' || (start && c.is_whitespace());
        }
        !quoted && c == split
    })
}

fn cells(line: &str, by: char) -> Vec<&str> {
    let line = line.trim_end_matches('\r');
    let line = if by == '|' {
        line.trim().trim_matches('|')
    } else {
        line
    };
    delimited(line, by, by)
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
        // Two sentences containing commas can resemble a CSV header and
        // row. Accept spaced values for quoted cells or compact headers.
        let compact_header = by != '|' && head.iter().any(|h| !h.contains(' '));
        delimited(&text[start + line.len()..], by, '\n')
            .skip(1)
            .filter(|l| {
                !l.bytes()
                    .all(|b| matches!(b, b'-' | b'+' | b'|' | b':' | b' ' | b'\r'))
            })
            .map(|l| (l.contains('"'), cells(l, by)))
            .take_while(|(_, row)| row.len() == head.len())
            .any(|(quoted, row)| {
                head.iter().zip(&row).any(|(h, c)| {
                    secret(h) && (compact_header || quoted || !c.contains(' ')) && literal(c)
                })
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
    delimited(rest, by, '\n').map(|l| cells(l, by)).any(|row| {
        row.get(name).is_some_and(|c| NAME.is_match(c))
            && row.get(value).is_some_and(|c| literal(c))
    })
}

// Fields such as label and text are too common to match in raw text. Look at
// them only inside a document that parses.
fn document(text: &str) -> bool {
    fn walk(v: &Value) -> bool {
        match v {
            Value::Object(map) => object(map) || map.values().any(walk),
            Value::Array(items) => list(items) || items.iter().any(walk),
            _ => false,
        }
    }
    let check = |s: &str| {
        s.trim_start().starts_with(['{', '['])
            && serde_json::from_str(s).is_ok_and(|v: Value| walk(&v))
    };
    check(text) || (text.contains('\n') && text.lines().any(check))
}

pub(super) fn found(text: &str, code: bool) -> bool {
    // Most text names no credential, so one scan settles it.
    let Some(first) = ANY.find(text) else {
        return false;
    };
    // No entry reaches back further than SPAN or the start of its line.
    let line = text[..first.start()].rfind('\n').map_or(0, |i| i + 1);
    let from = text
        .ceil_char_boundary(first.start().saturating_sub(SPAN))
        .min(line);
    let near = &text[from..];
    entry(near, code)
        || beside(near)
        || near.contains("</")
            && (xml(text)
                || ELEMENT.captures_iter(near).any(|m| literal(&m[1]))
                || ELEMENTS.captures_iter(near).any(|m| literal(&m[1])))
        || !code
            && (config(text)
                || table(text)
                || SPACED.captures_iter(near).any(|m| mixed(&m[1]))
                || document(text))
}

const NAME_KEYS: [&str; 8] = [
    "name",
    "key",
    "field",
    "param",
    "parameter",
    "variable",
    "property",
    "setting",
];
const LABEL_KEYS: [&str; 4] = ["label", "id", "title", "env"];

fn name_key(key: &str, names: &[&str]) -> bool {
    let lower = key.to_ascii_lowercase();
    names.iter().any(|n| lower.ends_with(n))
}

fn text_value_key(lower: &str) -> bool {
    lower.ends_with("value") || matches!(lower, "content" | "text" | "data" | "val" | "default")
}

// A pair requires both a label and a possible value. Numeric value
// fields are a subset of the same candidate keys.
pub(crate) fn may_have_pairs(keys: &[String]) -> bool {
    keys.iter()
        .any(|k| name_key(k, &NAME_KEYS) || name_key(k, &LABEL_KEYS))
        && keys
            .iter()
            .any(|key| text_value_key(&key.to_ascii_lowercase()))
}

pub(super) fn object(map: &Map<String, Value>) -> bool {
    let named = |names: &[&str]| {
        map.iter()
            .any(|(k, v)| name_key(k, names) && v.as_str().is_some_and(|s| NAME.is_match(s.trim())))
    };
    let strong = named(&NAME_KEYS);
    if !strong && !named(&LABEL_KEYS) {
        return false;
    }
    map.iter().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        let value = k.ends_with("value");
        match v {
            Value::String(s) if value && strong => literal(s),
            Value::String(s) => text_value_key(&k) && mixed(s),
            // A small number is a count, such as a token limit.
            Value::Number(n) => value && strong && n.to_string().len() >= 6,
            _ => false,
        }
    })
}

pub(super) fn list(items: &[Value]) -> bool {
    items
        .windows(2)
        .any(|w| match (w[0].as_str(), w[1].as_str()) {
            (Some(name), Some(value)) => NAME.is_match(name.trim()) && mixed(value),
            _ => false,
        })
}
