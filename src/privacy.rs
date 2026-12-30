// Never carry matched text, offsets or provider content into diagnostics.
mod pairs;
pub(crate) use pairs::may_have_pairs;
mod source;
use anyhow::Result;
use regex::Regex;
use serde_json::Value;
pub use source::{is_source, screen, Trace, View};
use std::{
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock,
    },
};

// One host policy per CLI process, including its I/O workers.
static STRICT: AtomicBool = AtomicBool::new(false);
pub fn strict_mode() {
    STRICT.store(true, Ordering::Relaxed);
}
pub(crate) fn strict() -> bool {
    STRICT.load(Ordering::Relaxed)
}
#[derive(Debug)]
pub struct Blocked {
    pub category: &'static str,
    pub path: Option<String>,
    pub line: Option<usize>,
}
impl Blocked {
    pub fn new(category: &'static str) -> Self {
        Self {
            category,
            path: None,
            line: None,
        }
    }
    pub fn at(&mut self, path: &str) {
        if path.len() <= 512
            && !path.chars().any(char::is_control)
            && !path.starts_with('/')
            && !path.contains([':', '\\'])
            && !path
                .split('/')
                .any(|p| matches!(p, "" | "." | "..") || protected(p))
            && text(path).is_ok()
        {
            self.path = Some(path.into());
        }
    }
}
impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sensitive data blocked")
    }
}
impl std::error::Error for Blocked {}

// Where text comes from decides what a bare word after a label can mean.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    // A file with a supported source extension, including its comments.
    Source,
    // Configuration, logs, child output and provider replies. A bare word
    // after a label is a secret here, never an identifier.
    External,
    // Text that already passed one of the checks above. A window can start
    // inside a comment, so its position in the original file is unknown.
    Released,
}

pub fn protected(name: &str) -> bool {
    let lower = name.trim_end_matches([' ', '.']).to_ascii_lowercase();
    let name = lower.as_str();
    if name.starts_with(".jialat-stage-")
        || name.starts_with(".jialat-result-")
        || name.starts_with(".jialat-receipt-")
        || name.contains(".env.")
        || name.starts_with(".env~")
    {
        return true;
    }
    matches!(
        name,
        ".envrc"
            | ".ssh"
            | ".aws"
            | ".azure"
            | ".gnupg"
            | ".kube"
            | ".docker"
            | ".netrc"
            | "_netrc"
            | ".npmrc"
            | ".pypirc"
            | ".git-credentials"
            | ".htpasswd"
            | ".pgpass"
            | "shadow"
            | "passwd"
            | "keychain"
            | "kubeconfig"
            | "auth.json"
            | "application_default_credentials.json"
    ) || [
        ".env",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        "id_dsa",
        ".secrets",
        ".credentials",
        "credentials",
        "secrets",
        "secret",
        "passwords",
        "password",
        "private_key",
        "service-account",
        "service_account",
    ]
    .iter()
    .any(|base| {
        name == *base
            || name
                .strip_prefix(base)
                .is_some_and(|s| s.starts_with(['.', '-', '_']))
    }) || [
        ".env",
        ".pem",
        ".der",
        ".jwk",
        ".key",
        ".p12",
        ".pfx",
        ".ppk",
        ".jks",
        ".keystore",
        ".kdbx",
        ".keychain-db",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

pub fn path(name: &str) -> Result<()> {
    if name.split(['/', '\\']).any(protected) || sensitive(name) || LABEL.is_match(name) {
        return Err(Blocked::new("protectedPath").into());
    }
    Ok(())
}

// Keep classification independent of output format. Match key names even
// when the value is short or has no recognizable token prefix.
const KEYS: &str = concat!(
    r"(?:password|passwd|passphrase|pwd|secret(?:[_ -]?string)?|token|api[_ -]?key|access[_ -]?key(?:[_ -]?id)?|",
    r"private[_ -]?key|authorization|cookie|session[_ -]?id|connection[_ -]?string|",
    r"database[_ -]?url|ssn|social[_ -]?security(?:[_ -]?number)?|passport(?:[_ -]?number)?|",
    r"credit[_ -]?card(?:[_ -]?number)?|card[_ -]?number|cvv|phone(?:[_ -]?number)?|",
    r"email(?:[_ -]?address)?|date[_ -]?of[_ -]?birth|dob|home[_ -]?address|full[_ -]?name|",
    r"(?:db|sql|root|user|admin|login|smtp|mail|ftp|redis|mongo|pg|postgres)[_-]?pass)",
    r"(?:_(?:prod|production|live|stage|staging|dev|test|old|new|primary|[0-9]+))?"
);
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i-u){KEYS}$")).unwrap());
static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    // Include Go's typed declarations and TypeScript's optional members.
    Regex::new(&format!(
        r#"(?i-u){KEYS}["']?(?:\?|[ \t]+(?:string|\[\]byte))?\s*[:=]"#
    ))
    .unwrap()
});
static CREDENTIAL: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(concat!(
        r"(?i-u)(?:-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY|PuTTY-User-Key-File-[0-9]+:|",
        r"bearer[ \t]+[a-z0-9._+/=-]{8,}|://[^/\s:@]+:[^\s/@]+@|",
        r"(?:gh[pousr]_|github_pat_|sk-(?:proj-)?|xox[baprs]-)[a-z0-9_-]{12,}|",
        r"(?:AKIA|ASIA)[A-Z0-9]{16}|eyJ[a-z0-9_-]{6,}\.[a-z0-9_-]{6,}\.[a-z0-9_-]{6,})"
    ))
    .unwrap()
});
static ARGUMENT: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(r"(?i-u)--(?:password|token|api-key|secret)\s+\S+").unwrap()
});
static EMAIL_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}").unwrap());
static PERSONAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u)(?:",
        r"\b[0-9]{3}-[0-9]{2}-[0-9]{4}\b|",
        r"\+[1-9][0-9]{0,2}[- .]?(?:\([0-9]{2,4}\)|[0-9]{2,4})[- .]?[0-9]{3,4}[- .]?[0-9]{3,4}\b|",
        r"\b[0-9]{3}[- .][0-9]{3}[- .][0-9]{4}\b|",
        r"\b[0-9]{4}(?:[ -]?[0-9]{4}){3}\b)"
    ))
    .unwrap()
});

static BASIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)basic[ \t]+([a-z0-9._+/=-]{4,})").unwrap());

fn basic_payload(payload: &str) -> bool {
    use base64::{
        engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
        Engine,
    };
    // A period or comma at the end of prose is not part of the credentials.
    // Keep memory bounded even for a long unbroken input.
    let bytes = payload.trim_end_matches(['.', '=']).as_bytes();
    let mut decoded = [0u8; 768];
    for chunk in bytes.chunks(1024) {
        let Ok(n) = STANDARD_NO_PAD
            .decode_slice(chunk, &mut decoded)
            .or_else(|_| URL_SAFE_NO_PAD.decode_slice(chunk, &mut decoded))
        else {
            return false;
        };
        if decoded[..n].contains(&b':') {
            return true;
        }
    }
    false
}

// Sixteen digits are common in numeric code. Require an issuer prefix and a
// valid check digit before calling them a card number.
fn payment_card(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let n = u32::from(b - b'0') << (i % 2);
            n / 10 + n % 10
        })
        .sum();
    matches!(digits.first(), Some(b'2'..=b'6')) && sum.is_multiple_of(10)
}

// On long inputs, a single negative scan can rule out the pattern
// families. Use the exact classifiers' expressions. Any potential match
// takes the full path, in the original priority order, on the entire text.
static PATTERNS: LazyLock<regex::bytes::RegexSet> = LazyLock::new(|| {
    regex::bytes::RegexSet::new([
        CREDENTIAL.as_str(),
        ARGUMENT.as_str(),
        BASIC.as_str(),
        EMAIL_PATTERN.as_str(),
        PERSONAL.as_str(),
        LABEL.as_str(),
    ])
    .expect("screening expressions")
});
static SOURCE_PATTERNS: LazyLock<regex::bytes::RegexSet> = LazyLock::new(|| {
    regex::bytes::RegexSet::new([
        CREDENTIAL.as_str(),
        EMAIL_PATTERN.as_str(),
        PERSONAL.as_str(),
    ])
    .expect("source screening expressions")
});

type Finding = (&'static str, Option<usize>);

fn category(text: &str, origin: Origin) -> Option<Finding> {
    if text.len() < 4 {
        return None;
    }
    if origin == Origin::Source {
        if text.len() >= 256 * 1024 && !SOURCE_PATTERNS.is_match(text.as_bytes()) {
            return None;
        }
        return pattern_category(text, origin);
    }
    if text.len() < 256 * 1024 || PATTERNS.is_match(text.as_bytes()) {
        if let Some(reason) = pattern_category(text, origin) {
            return Some(reason);
        }
    }
    // A secret stored apart from its name matches none of these patterns, so
    // the combined scan above can never rule it out.
    pairs::found(text, origin != Origin::External).then_some(("literalCredential", None))
}

fn pattern_category(text: &str, origin: Origin) -> Option<Finding> {
    if let Some(hit) = CREDENTIAL.find(text.as_bytes()) {
        return Some((
            if hit.as_bytes().starts_with(b"-----") || hit.as_bytes().starts_with(b"PuTTY") {
                "privateKey"
            } else {
                "credential"
            },
            Some(hit.start()),
        ));
    }
    if origin != Origin::Source {
        if let Some(hit) = ARGUMENT.find(text.as_bytes()) {
            return Some(("credential", Some(hit.start())));
        }
        if let Some(hit) = BASIC.captures_iter(text).find(|m| {
            let hit = m.get(0).unwrap();
            let prefix = text[..hit.start()]
                .rsplit(['\n', '\r'])
                .next()
                .unwrap_or("")
                .trim_end();
            let payload = &m[1];
            let tail = &text[hit.end()..];
            if basic_payload(payload) {
                return true;
            }
            if payload.len() < 8 {
                return false;
            }
            let sentence = tail
                .strip_prefix(' ')
                .and_then(|s| s.chars().next())
                .is_some_and(|ch| ch.is_ascii_alphabetic())
                || tail.starts_with(": ")
                || tail.starts_with(":\n")
                || tail.starts_with(":\r");
            let word = payload.trim_end_matches('.');
            let prose = word.split('-').all(|s| {
                !s.is_empty()
                    && s.bytes().all(|b| b.is_ascii_alphabetic())
                    && s.bytes().skip(1).all(|b| b.is_ascii_lowercase())
            }) && !prefix.ends_with([':', '=', '"', '\''])
                && (sentence
                    || prefix.contains("//")
                    || prefix.contains("\"\"\"")
                    || prefix.ends_with("/*")
                    || !prefix.is_empty() && !tail.trim().is_empty());
            strict() || !prose
        }) {
            return Some(("credential", Some(hit.get(0).unwrap().start())));
        }
    }
    if text.contains('@') {
        if let Some(hit) = EMAIL_PATTERN.find(text) {
            return Some(("personalData", Some(hit.start())));
        }
    }
    if let Some(hit) = PERSONAL.find_iter(text).find(|m| {
        // Decimal fractional digits are not a standalone card number.
        let prefix = &text.as_bytes()[..m.start()];
        let digits: Vec<u8> = m.as_str().bytes().filter(u8::is_ascii_digit).collect();
        strict()
            || digits.len() != 16
            || m.as_str().starts_with('+')
            || payment_card(&digits)
                && !(m.as_str().len() == 16
                    && matches!(prefix, [.., d, b'.'] if d.is_ascii_digit()))
    }) {
        return Some(("personalData", Some(hit.start())));
    }
    if origin != Origin::Source && (text.contains(':') || text.contains('=')) {
        if let Some(hit) = LABEL
            .find_iter(text)
            .find(|hit| strict() || !source::declaration(text, *hit, origin == Origin::Released))
        {
            return Some(("literalCredential", Some(hit.start())));
        }
    }
    None
}

pub fn sensitive(text: &str) -> bool {
    category(text, Origin::Released).is_some()
}

// Terminal colors can otherwise split a sensitive label into harmless pieces.
pub fn unstyled(s: &str) -> std::borrow::Cow<'_, str> {
    static CSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    if !s.contains('\x1b') {
        return s.into();
    }
    CSI.replace_all(s, "")
}

// Recheck text at an output boundary. Use `external` or `file` where text
// first enters the process.
pub fn text(s: &str) -> Result<()> {
    check(s, Origin::Released)
}

pub fn external(s: &str) -> Result<()> {
    check(s, Origin::External)
}

// A child can split a label across descriptors. Screen both concatenation
// orders before either stream is projected, excerpted or parsed for display.
pub fn capture(stdout: &str, stderr: &str) -> Result<()> {
    captured_text(stdout, false)?;
    captured_text(stderr, false)?;
    if !stdout.is_empty() && !stderr.is_empty() {
        captured_text(&format!("{stdout}{stderr}"), true)?;
        captured_text(&format!("{stderr}{stdout}"), true)?;
    }
    Ok(())
}

fn captured_text(text: &str, joined: bool) -> Result<()> {
    external(text)?;
    if !text.contains('\\') {
        return Ok(());
    }
    // Escaped whitespace can hide the separator in a labelled value. Check
    // complete reports first, then individual JSON records in mixed logs.
    let plain = unstyled(text);
    let body = plain.trim_start();
    if body.starts_with(['{', '[', '"']) {
        if let Ok(data) = crate::json::parse(body.as_bytes()) {
            return external_value(&data);
        }
    }
    for line in body.lines().map(str::trim_start) {
        if !line.starts_with(['{', '[', '"']) || !line.contains('\\') {
            continue;
        }
        match crate::json::parse(line.as_bytes()) {
            Ok(data) => external_value(&data)?,
            // Never release an ambiguous escaped object as a raw tail.
            // Concatenating two independent streams can itself break JSON.
            Err(_)
                if !joined && line.starts_with('{') && line[1..].trim_start().starts_with('"') =>
            {
                return Err(Blocked::new("sensitiveData").into());
            }
            Err(_) => (),
        }
    }
    Ok(())
}

pub fn file(path: &str, s: &str) -> Result<()> {
    check(s, source::origin(path))
}

fn check(s: &str, origin: Origin) -> Result<()> {
    let plain = unstyled(s);
    if plain.len() != s.len() {
        check_text(&plain, origin)?;
    }
    check_text(s, origin)
}

fn check_text(s: &str, origin: Origin) -> Result<()> {
    if let Some((reason, at)) = category(s, origin) {
        let mut blocked = Blocked::new(reason);
        blocked.line = at.map(|i| memchr::memchr_iter(b'\n', &s.as_bytes()[..i]).count() + 1);
        return Err(blocked.into());
    }
    // Detect escaped ASCII labels and addresses without allocating an
    // entire JSON tree just because the file contains escaped Unicode.
    if s.contains("\\u00") {
        let mut normalized = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find("\\u00") {
            normalized.push_str(&rest[..i]);
            rest = &rest[i + 4..];
            if let Some(byte) = rest.get(..2).and_then(|v| u8::from_str_radix(v, 16).ok()) {
                normalized.push(byte as char);
                rest = &rest[2..];
            } else {
                normalized.push_str("\\u00");
            }
        }
        normalized.push_str(rest);
        if let Some((reason, _)) = category(&normalized, origin) {
            return Err(Blocked::new(reason).into());
        }
    }
    Ok(())
}

pub fn value(data: &Value) -> Result<()> {
    check_value(data, Origin::Released, &Trace::Plain)
}

pub fn external_value(data: &Value) -> Result<()> {
    check_value(data, Origin::External, &Trace::Plain)
}

// Only for the argument decoder, which checks the schema keys once and
// each scalar (including defaults) before storing it in a typed column.
pub(crate) fn checked_record_pairs(data: &Value) -> Result<()> {
    let Value::Object(map) = data else {
        return value(data);
    };
    if pairs::object(map) {
        return Err(Blocked::new("sensitiveField").into());
    }
    Ok(())
}

fn check_value(data: &Value, origin: Origin, trace: &Trace) -> Result<()> {
    match data {
        Value::String(s) if trace.trusted() => check(s, Origin::Source)?,
        Value::String(s) => check(s, origin)?,
        Value::Object(map) => {
            checked_record_pairs(data)?;
            for (key, item) in map {
                let key_origin = if trace.source_key(key) {
                    Origin::Source
                } else {
                    origin
                };
                if KEY.is_match(key) || check(key, key_origin).is_err() {
                    return Err(Blocked::new("sensitiveField").into());
                }
                check_value(item, origin, trace.field(key))?;
            }
        }
        Value::Array(items) => {
            if pairs::list(items) {
                return Err(Blocked::new("sensitiveField").into());
            }
            for (i, item) in items.iter().enumerate() {
                check_value(item, origin, trace.index(i))?;
            }
        }
        Value::Number(n)
            if n.as_u64().is_some_and(|v| {
                (1_000_000_000_000_000..10_000_000_000_000_000).contains(&v)
                    && (strict() || payment_card(v.to_string().as_bytes()))
            }) =>
        {
            return Err(Blocked::new("personalData").into())
        }
        _ => (),
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn combined_scan_agrees_with_full_classification() {
    let pad = "log π 200\n".repeat(27_000);
    for (piece, blocked) in [
        ("status=200", false),
        ("-----BEGIN PRIVATE KEY-----", true),
        ("Basic dGVzdDph", true),
        ("contact@example.com", true),
        ("123-45-6789", true),
        ("password = \"test-only\"", true),
        ("let password: String = get_value()", false),
    ] {
        for long in [
            format!("{piece}\n{pad}"),
            format!("{pad}{piece}"),
            format!("{pad}{piece}\n{pad}"),
        ] {
            for origin in [
                Origin::External,
                Origin::Released,
                source::origin("test.rs"),
            ] {
                let expected = pattern_category(&long, origin);
                if blocked && origin != Origin::Source {
                    assert!(expected.is_some())
                }
                assert_eq!(category(&long, origin), expected);
            }
        }
    }
    let table = "| Setting | Password |\n|---|---|\n| db | hunter2xK9 |\n";
    for long in [format!("{table}{pad}"), format!("{pad}{table}")] {
        assert!(category(&long, Origin::External).is_some());
    }
    for piece in [r"contact\u0040example.com", "pass\x1b[31mword=demo"] {
        assert!(external(&format!("{pad}{piece}")).is_err());
    }
}
