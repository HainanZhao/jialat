// Never carry matched text, offsets or provider content into diagnostics.
mod source;
use anyhow::Result;
use regex::Regex;
use serde_json::Value;
pub use source::{screen, View};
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
fn strict() -> bool {
    STRICT.load(Ordering::Relaxed)
}
#[derive(Debug)]
pub struct Blocked {
    pub category: &'static str,
    pub path: Option<String>,
}
impl Blocked {
    pub fn new(category: &'static str) -> Self {
        Self {
            category,
            path: None,
        }
    }
    pub fn at(&mut self, path: &str) {
        if path.len() <= 512
            && !path.chars().any(char::is_control)
            && !path.starts_with('/')
            && !path.contains([':', '\\'])
            && !path.split('/').any(|p| matches!(p, "" | "." | ".."))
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

pub fn protected(name: &str) -> bool {
    let lower = name.trim_end_matches([' ', '.']).to_ascii_lowercase();
    let name = lower.as_str();
    if name.starts_with(".jialat-stage-") || name.contains(".env.") || name.starts_with(".env~") {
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
    r"(?:password|passwd|passphrase|pwd|secret|token|api[_ -]?key|access[_ -]?key(?:[_ -]?id)?|",
    r"private[_ -]?key|authorization|cookie|session[_ -]?id|connection[_ -]?string|",
    r"database[_ -]?url|ssn|social[_ -]?security(?:[_ -]?number)?|passport(?:[_ -]?number)?|",
    r"credit[_ -]?card(?:[_ -]?number)?|card[_ -]?number|cvv|phone(?:[_ -]?number)?|",
    r"email(?:[_ -]?address)?|date[_ -]?of[_ -]?birth|dob|home[_ -]?address|full[_ -]?name)"
);
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i-u){KEYS}$")).unwrap());
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r#"(?i-u){KEYS}["']?\s*[:=]"#)).unwrap());
static CREDENTIAL: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(concat!(
        r"(?i-u)(?:-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY|PuTTY-User-Key-File-[0-9]+:|",
        r"bearer[ \t]+[a-z0-9._+/=-]{8,}|://[^/\s:@]+:[^\s/@]+@|",
        r"(?:gh[pousr]_|github_pat_|sk-(?:proj-)?|xox[baprs]-)[a-z0-9_-]{12,}|",
        r"(?:AKIA|ASIA)[A-Z0-9]{16}|eyJ[a-z0-9_-]{6,}\.[a-z0-9_-]{6,}\.[a-z0-9_-]{6,}|",
        r"--(?:password|token|api-key|secret)\s+\S+)"
    ))
    .unwrap()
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
    LazyLock::new(|| Regex::new(r"(?i-u)basic[ \t]+([a-z0-9._+/=-]{8,})").unwrap());

fn category(text: &str) -> Option<&'static str> {
    if text.len() < 4 {
        return None;
    }
    if let Some(hit) = CREDENTIAL.find(text.as_bytes()) {
        return Some(
            if hit.as_bytes().starts_with(b"-----") || hit.as_bytes().starts_with(b"PuTTY") {
                "privateKey"
            } else {
                "credential"
            },
        );
    }
    // Avoid treating ordinary prose such as "basic arithmetic" as a header.
    if text.len() >= 14
        && BASIC.captures_iter(text).any(|m| {
            let hit = m.get(0).unwrap();
            let prefix = text[..hit.start()]
                .rsplit(['\n', '\r'])
                .next()
                .unwrap_or("")
                .trim_end();
            let payload = &m[1];
            let tail = &text[hit.end()..];
            let sentence = tail
                .strip_prefix(' ')
                .and_then(|s| s.chars().next())
                .is_some_and(|ch| ch.is_ascii_alphabetic())
                || tail.starts_with(": ");
            let prose = payload.bytes().all(|b| b.is_ascii_alphabetic())
                && payload.bytes().skip(1).all(|b| b.is_ascii_lowercase())
                && !prefix.ends_with([':', '=', '"', '\''])
                && (sentence
                    || prefix.contains("//")
                    || prefix.contains("\"\"\"")
                    || prefix.ends_with("/*")
                    || !prefix.is_empty() && !tail.trim().is_empty());
            strict() || !prose
        })
    {
        return Some("credential");
    }
    if (text.contains('@') && EMAIL_PATTERN.is_match(text))
        || (text.len() >= 9
            && PERSONAL.find_iter(text).any(|m| {
                // Decimal fractional digits are not a standalone card number.
                let prefix = &text.as_bytes()[..m.start()];
                strict()
                    || m.as_str().len() != 16
                    || !m.as_str().bytes().all(|b| b.is_ascii_digit())
                    || !matches!(prefix, [.., d, b'.'] if d.is_ascii_digit())
            }))
    {
        return Some("personalData");
    }
    if (text.contains(':') || text.contains('='))
        && LABEL
            .find_iter(text)
            .any(|hit| strict() || !source::declaration(text, hit))
    {
        return Some("literalCredential");
    }
    None
}

pub fn sensitive(text: &str) -> bool {
    category(text).is_some()
}

// Terminal colors can otherwise split a sensitive label into harmless pieces.
pub fn unstyled(s: &str) -> std::borrow::Cow<'_, str> {
    static CSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    if !s.contains('\x1b') {
        return s.into();
    }
    CSI.replace_all(s, "")
}

pub fn text(s: &str) -> Result<()> {
    let plain = unstyled(s);
    if plain.len() != s.len() {
        check_text(&plain)?;
    }
    check_text(s)
}

fn check_text(s: &str) -> Result<()> {
    if let Some(reason) = category(s) {
        return Err(Blocked::new(reason).into());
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
        if let Some(reason) = category(&normalized) {
            return Err(Blocked::new(reason).into());
        }
    }
    Ok(())
}

pub fn value(data: &Value) -> Result<()> {
    match data {
        Value::String(s) => text(s)?,
        Value::Object(map) => {
            for (key, item) in map {
                if KEY.is_match(key) || sensitive(key) {
                    return Err(Blocked::new("sensitiveField").into());
                }
                value(item)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                value(item)?;
            }
        }
        Value::Number(n)
            if n.as_u64()
                .is_some_and(|v| (1_000_000_000_000_000..10_000_000_000_000_000).contains(&v)) =>
        {
            return Err(Blocked::new("personalData").into())
        }
        _ => (),
    }
    Ok(())
}
