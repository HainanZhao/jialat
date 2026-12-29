// Counts and exit status are resolved separately. Never use a diagnostic as
// proof of success, and never publish an unscreened fragment of either stream.
use crate::{json::bounded, privacy, process::Output};
use regex::Regex;
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock};

pub(super) fn empty() -> Value {
    json!({"recognized":false,"withheld":false,"truncated":false,
        "stdoutTail":null,"stderrTail":null,"failures":[]})
}

fn screened(output: &Output) -> Option<(String, String)> {
    if !output.complete {
        return None;
    }
    let stdout = std::str::from_utf8(&output.stdout).ok()?;
    let stderr = std::str::from_utf8(&output.stderr).ok()?;
    for stream in [stdout, stderr] {
        if stream.contains('\0') {
            return None;
        }
        privacy::external(stream).ok()?;
    }
    if !stdout.is_empty() && !stderr.is_empty() {
        privacy::external(&format!("{stdout}{stderr}")).ok()?;
        privacy::external(&format!("{stderr}{stdout}")).ok()?;
    }
    Some((
        privacy::unstyled(stdout).into_owned(),
        privacy::unstyled(stderr).into_owned(),
    ))
}

// Budget encoded bytes, including JSON escapes. Keep complete lines only.
fn tail(text: &str) -> (Value, bool) {
    if text.is_empty() {
        return (Value::Null, false);
    }
    let mut size = 2;
    let mut bytes = 0;
    for line in text.split_inclusive('\n').rev() {
        let Ok(encoded) = bounded(&line, 800) else {
            break;
        };
        size += encoded.len() - 2;
        if size > 800 {
            break;
        }
        bytes += line.len();
    }
    if bytes == 0 {
        return (Value::Null, true);
    }
    (json!(&text[text.len() - bytes..]), bytes < text.len())
}

static LOCATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?):([0-9]+)(?::[0-9]+)?:?$").unwrap());
static PYTHON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^File "([^"]+)", line ([0-9]+)"#).unwrap());
static TAP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^not ok(?: [0-9]+)?(?: -)? (.+)$").unwrap());

fn location(s: &str) -> (Option<&str>, Option<i64>) {
    let Some(m) = LOCATION.captures(s).or_else(|| PYTHON.captures(s)) else {
        return (None, None);
    };
    (Some(m.get(1).unwrap().as_str()), m[2].parse().ok())
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    for q in ['\'', '"'] {
        if let Some(raw) = s.strip_prefix(q).and_then(|v| v.strip_suffix(q)) {
            return raw;
        }
    }
    s
}

#[derive(Default)]
struct Failure<'a> {
    name: &'a str,
    message: &'a str,
    path: Option<&'a str>,
    line: Option<i64>,
}

// Only resolve the approved directory. A diagnostic is untrusted and
// cannot authorize probing an arbitrary path on the host.
fn relative_path(raw: &str, root: &Path) -> Option<String> {
    let path = Path::new(raw);
    let relative = if path.is_absolute() {
        if let Ok(local) = path.strip_prefix(root) {
            local
        } else {
            path.strip_prefix(root.canonicalize().ok()?).ok()?
        }
    } else {
        path
    };
    let name = relative.to_str()?.replace('\\', "/");
    crate::toolkit::checked_parts(&name).ok()?;
    Some(name)
}

fn failures(stdout: &str, stderr: &str, limit: usize, root: &Path) -> Vec<Value> {
    let mut items = Vec::new();
    let mut used = 2;
    let mut push = |f: Failure<'_>| {
        let path = f.path.and_then(|p| relative_path(p, root));
        let item =
            json!({"name":f.name,"message":f.message,"path":path,"line":f.line.filter(|n|*n>0)});
        let Ok(encoded) = bounded(&item, 1800) else {
            return false;
        };
        used += encoded.len() + 1;
        if used > 1800 || f.name.is_empty() {
            return false;
        }
        items.push(item);
        items.len() < limit.min(8)
    };
    if stdout.trim_start().starts_with('{') {
        if let Ok(data) = crate::json::parse(stdout.as_bytes()) {
            if let Some(rows) = data["failures"].as_array() {
                for row in rows {
                    let (Some(name), Some(message)) =
                        (row["name"].as_str(), row["message"].as_str())
                    else {
                        break;
                    };
                    if !push(Failure {
                        name,
                        message,
                        path: row["path"].as_str(),
                        line: row["line"].as_i64(),
                    }) {
                        break;
                    }
                }
            }
        }
        return items;
    }
    let rust = stdout.lines().any(|line| line.starts_with("test result: "));
    let tap = stdout.lines().any(|line| line.starts_with("# fail "));
    let stream = if rust || tap || stdout.lines().any(|line| line.starts_with("Ran ")) {
        stdout
    } else {
        stderr
    };
    let mut current: Option<Failure<'_>> = None;
    for line in stream.lines().map(str::trim) {
        let name = if rust {
            line.strip_prefix("---- ")
                .and_then(|s| s.strip_suffix(" stdout ----"))
        } else if tap {
            TAP.captures(line).map(|m| m.get(1).unwrap().as_str())
        } else {
            line.strip_prefix("FAIL: ")
                .or_else(|| line.strip_prefix("ERROR: "))
        };
        if let Some(name) = name {
            if let Some(previous) = current.take() {
                if !push(previous) {
                    return items;
                }
            }
            current = Some(Failure {
                name,
                ..Default::default()
            });
            continue;
        }
        let Some(f) = &mut current else { continue };
        if rust {
            if let Some((_, p)) = line.split_once("panicked at ") {
                (f.path, f.line) = location(p);
                f.message = "";
            } else if f.message.is_empty() && !line.is_empty() && line != "failures:" {
                f.message = line;
            }
        } else if tap {
            if let Some(p) = line.strip_prefix("location:") {
                (f.path, f.line) = location(unquote(p));
            } else if let Some(message) = line.strip_prefix("error:") {
                f.message = unquote(message);
            }
        } else if line.starts_with("File ") {
            (f.path, f.line) = location(line);
        } else if line.contains(": ") && !line.starts_with("Ran ") {
            f.message = line;
        }
    }
    if let Some(f) = current {
        push(f);
    }
    items
}

pub(super) fn describe(
    output: &Output,
    counts: Option<(u32, u32)>,
    status: &str,
    root: &Path,
) -> Value {
    let mut report = empty();
    report["recognized"] = json!(counts.is_some());
    if status == "passed" {
        return report;
    }
    let Some((out, err)) = screened(output) else {
        report["withheld"] = json!(true);
        return report;
    };
    let expected = counts.map_or(0, |(_, failed)| failed as usize);
    let items = if expected > 0 {
        failures(&out, &err, expected, root)
    } else {
        Vec::new()
    };
    let mut truncated = items.len() < expected;
    if items.is_empty() {
        for (key, stream) in [("stdoutTail", out), ("stderrTail", err)] {
            let (text, shortened) = tail(&stream);
            report[key] = text;
            truncated |= shortened;
        }
    }
    report["truncated"] = json!(truncated);
    report["failures"] = Value::Array(items);
    if privacy::value(&report).is_err() {
        report = empty();
        report["recognized"] = json!(counts.is_some());
        report["withheld"] = json!(true);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_cannot_escape_project() {
        let root = std::env::current_dir().unwrap();
        for path in ["../outside.rs", "../../.env", "keys/private.pem"] {
            assert!(relative_path(path, &root).is_none());
        }
        let outside = root.parent().unwrap().join("outside.rs");
        assert!(relative_path(outside.to_str().unwrap(), &root).is_none());
    }

    #[test]
    fn bounded_failure_list_excludes_passing_tests() {
        let text = (0..40)
            .map(|i| format!("not ok {i} - test_{i}\n  error: 'detail'\n"))
            .collect::<String>()
            + "# fail 40\n";
        let rows = failures(&text, "", 40, Path::new("."));
        assert_eq!(rows.len(), 8);
        assert!(bounded(&rows, 1800).is_ok());
    }
}
