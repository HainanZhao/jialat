// A cursor is a consistency check, never a grant. Always reopen through the
// current directory capability and check the entire snapshot before selection.
use crate::{privacy, toolkit};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use same_file::Handle;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
};

const SNAPSHOT: u64 = 16 * 1024 * 1024;
// Leave room in the CLI envelope for a cursor, flags and a job summary.
const PAGE_BYTES: usize = 3200;

// Match common diagnostics, never use the absence of a match as proof
// of success. Selection and cursor accounting use the original bytes.
fn failure_line(line: &str) -> bool {
    static FAILURE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i-u)(?:^\s*(?:not ok\b|traceback \(most recent call last\)|--- FAIL:|",
            r"fail(?:ed)?(?:\s|:|$)|\[error\]|[a-z0-9_.]*(?:error|exception):)|",
            r"\b(?:fatal|error|panic|panicked)(?:\b[:\[]|\s+at\b)|",
            r"^\s*(?:fatal|error|panic)\b|\.\.\. FAILED\b|\bERROR\s+-\s+)"
        ))
        .unwrap()
    });
    FAILURE.is_match(&privacy::unstyled(line))
}

fn cursor(file: &Handle, op: &str, path: &str, prefix: &str) -> String {
    let mut id = DefaultHasher::new();
    file.hash(&mut id);
    let digest = Sha256::new()
        .chain_update(id.finish().to_le_bytes())
        .chain_update(op.as_bytes())
        .chain_update([0])
        .chain_update(path.as_bytes())
        .chain_update([0])
        .chain_update(prefix.as_bytes())
        .finalize();
    format!("v1:{}:{digest:x}", prefix.len())
}

fn resume(file: &Handle, op: &str, path: &str, text: &str, after: &str) -> Result<usize> {
    if after.is_empty() {
        return Ok(0);
    }
    let offset: usize = after
        .split(':')
        .nth(1)
        .context("invalid log cursor")?
        .parse()
        .context("invalid log cursor")?;
    let prefix = text.get(..offset).context("stale log cursor")?;
    ensure!(cursor(file, op, path, prefix) == after, "stale log cursor");
    // Appending to a final, unterminated line would change an emitted record.
    ensure!(
        offset == 0 || offset == text.len() || prefix.ends_with('\n'),
        "stale log cursor"
    );
    Ok(offset)
}

pub fn page(
    root: &Dir,
    op: &str,
    path: &str,
    after: &str,
    limit: i64,
    finished: bool,
) -> Result<Value> {
    ensure!((1..=100).contains(&limit), "log limit must be 1 to 100");
    ensure!(after.len() <= 96, "invalid log cursor");
    let file = Handle::from_file(toolkit::log_file(root, path)?.into_std())?;
    let before = file.as_file().metadata()?;
    ensure!(
        before.is_file() && before.len() <= SNAPSHOT,
        "expected a log up to 16 MiB"
    );
    let mut text = String::new();
    file.as_file()
        .take(SNAPSHOT + 1)
        .read_to_string(&mut text)?;
    let end = file.as_file().metadata()?;
    ensure!(
        text.len() as u64 == before.len()
            && end.len() == before.len()
            && end.modified()? == before.modified()?,
        "log changed during read"
    );
    ensure!(!text.contains('\0'), "binary log rejected");
    let view = privacy::screen(path, text)?;
    let text = view.text;
    let mut offset = resume(&file, op, path, &text, after)?;
    let mut number = text[..offset].bytes().filter(|&b| b == b'\n').count();
    let available = if finished || offset == text.len() {
        text.len()
    } else {
        text.rfind('\n').map_or(0, |i| i + 1)
    };
    let mut lines = Vec::new();
    let mut budget = PAGE_BYTES;
    for line in text[offset..available].split_inclusive('\n') {
        number += 1;
        if op == "failures" && !failure_line(line) {
            offset += line.len();
            continue;
        }
        if lines.len() == limit as usize {
            break;
        }
        // Remove only a complete terminator. A final bare CR is content.
        // Keep the original length below for byte offsets and cursor hashes.
        let shown = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(line);
        let row = json!({"line":number,"text":shown});
        match crate::json::bounded(&row, budget) {
            Ok(encoded) => budget = budget.saturating_sub(encoded.len() + 1),
            Err(_) if lines.is_empty() => anyhow::bail!("log line {number} exceeds page size"),
            Err(_) => break,
        }
        lines.push(row);
        offset += line.len();
    }
    Ok(
        json!({"lines":lines, "redactions":view.hidden.len(), "next":cursor(&file,op,path,&text[..offset]),
        "more":offset < available, "pending":available < text.len()}),
    )
}
