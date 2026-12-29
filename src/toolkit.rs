use crate::privacy;
use anyhow::{anyhow, ensure, Context, Result};
use cap_std::fs::Dir;
use globset::{GlobBuilder, GlobMatcher};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
};

const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_ROWS: usize = 20;

fn metadata_name(name: &str) -> bool {
    [".git", ".hg", ".svn"]
        .iter()
        .any(|m| name.eq_ignore_ascii_case(m))
}
fn load(dir: &Dir, name: &str, limit: u64) -> Result<Vec<u8>> {
    let meta = dir.symlink_metadata(name)?;
    ensure!(
        meta.is_file() && !meta.is_symlink(),
        "expected regular file"
    );
    ensure!(meta.len() <= limit, "file exceeds {limit} bytes");
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    dir.open(name)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!((bytes.len() as u64) <= limit, "file exceeds {limit} bytes");
    Ok(bytes)
}
pub(crate) fn checked_parts(path: &str) -> Result<Vec<&str>> {
    privacy::path(path)?;
    let parts: Vec<_> = path.split('/').collect();
    ensure!(
        parts.iter().all(|p| !matches!(*p, "" | "." | "..")
            && !metadata_name(p)
            && !p.contains(['\\', ':', '\0'])),
        "invalid relative path '{path}'"
    );
    Ok(parts)
}
fn directory(root: &Dir, parts: &[&str]) -> Result<Dir> {
    let mut dir = root.try_clone()?;
    for part in parts {
        let meta = dir.symlink_metadata(part)?;
        ensure!(
            meta.is_dir() && !meta.is_symlink(),
            "expected a directory without links"
        );
        dir = dir.open_dir(part)?;
    }
    Ok(dir)
}
pub fn log_file(root: &Dir, path: &str) -> Result<cap_std::fs::File> {
    let parts = checked_parts(path)?;
    let (file, parent) = parts.split_last().unwrap();
    let dir = directory(root, parent)?;
    let meta = dir.symlink_metadata(file)?;
    ensure!(
        meta.is_file() && !meta.is_symlink(),
        "expected a regular log file"
    );
    Ok(dir.open(file)?)
}
pub fn read(root: &Dir, path: &str) -> Result<String> {
    let parts = checked_parts(path)?;
    let (file, parent) = parts.split_last().unwrap();
    let text = String::from_utf8(load(&directory(root, parent)?, file, MAX_FILE)?)?;
    privacy::text(&text)?;
    Ok(text)
}

#[derive(Default)]
pub struct Search {
    pub total: u64,
    pub rows: Vec<Value>,
    pub binary: u64,
    pub protected: u64,
}
pub fn search(
    root: &Dir,
    query: &str,
    pattern: &str,
    regex: bool,
    preview: bool,
) -> Result<Search> {
    ensure!(
        !query.is_empty() && !query.contains(['\n', '\r', '\0']),
        "expected nonempty single-line literal"
    );
    let regex = if regex {
        let expr = regex_syntax::Parser::new().parse(query)?;
        ensure!(
            expr.properties().minimum_len().is_some_and(|n| n > 0),
            "regex must consume at least one character"
        );
        Some(
            regex::RegexBuilder::new(query)
                .size_limit(4 * 1024 * 1024)
                .build()?,
        )
    } else {
        None
    };
    let matcher = glob(pattern)?;
    let mut scan = Scan {
        query,
        regex,
        minimum: None,
        matcher,
        preview,
        ignores: vec![],
        out: Search::default(),
    };
    scan.walk(root, "", 0)?;
    Ok(scan.out)
}
struct Scan<'a> {
    query: &'a str,
    regex: Option<regex::Regex>,
    minimum: Option<i64>,
    matcher: GlobMatcher,
    preview: bool,
    ignores: Vec<Gitignore>,
    out: Search,
}
impl Scan<'_> {
    fn walk(&mut self, dir: &Dir, prefix: &str, depth: usize) -> Result<()> {
        ensure!(depth <= 128, "directory nesting exceeds 128 at {prefix}");
        let mut entries = vec![];
        for e in dir.entries()? {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("non-UTF8 filename under {prefix}"))?;
            let ty = e.file_type()?;
            if metadata_name(&name) || ty.is_symlink() || !(ty.is_dir() || ty.is_file()) {
                continue;
            }
            if privacy::protected(&name) || privacy::sensitive(&name) {
                self.out.protected += 1;
                continue;
            }
            entries.push((name, ty.is_dir()));
        }
        let before = self.ignores.len();
        for rules in [".gitignore", ".ignore"] {
            if entries
                .iter()
                .any(|(name, is_dir)| name == rules && !is_dir)
            {
                let mut builder = GitignoreBuilder::new(Path::new(prefix));
                let text = String::from_utf8(load(dir, rules, 1024 * 1024)?)
                    .with_context(|| format!("{prefix}{rules}"))?;
                privacy::text(&text)?;
                for line in text.lines() {
                    builder.add_line(None, line)?;
                }
                self.ignores.push(builder.build()?);
            }
        }
        if self.minimum.is_some() || (self.preview && self.out.rows.len() < MAX_ROWS) {
            entries
                .sort_by_cached_key(|(name, d)| if *d { format!("{name}/") } else { name.clone() });
        }
        for (name, is_dir) in entries {
            let path = format!("{prefix}{name}");
            if self
                .ignores
                .iter()
                .rev()
                .map(|g| g.matched(&path, is_dir))
                .find(|m| !m.is_none())
                .is_some_and(|m| m.is_ignore())
            {
                continue;
            }
            if is_dir {
                let sub = dir.open_dir(&name).with_context(|| path.clone())?;
                self.walk(&sub, &format!("{path}/"), depth + 1)?;
            } else if self.matcher.is_match(&path) {
                if let Some(min) = self.minimum {
                    let bytes = i64::try_from(dir.symlink_metadata(&name)?.len())?;
                    if bytes >= min {
                        self.out.rows.push(json!({"path":path,"bytes":bytes}));
                    }
                } else {
                    self.scan(dir, &name, &path).with_context(|| path.clone())?;
                }
            }
        }
        self.ignores.truncate(before);
        Ok(())
    }

    // Stream one line at a time. A NUL anywhere excludes the entire file,
    // including earlier matches already seen in the same scan.
    fn scan(&mut self, dir: &Dir, name: &str, path: &str) -> Result<()> {
        const MAX_LINE: u64 = 8 * 1024 * 1024;
        let first_row = self.out.rows.len();
        let mut matches = 0;
        let mut reader = BufReader::with_capacity(64 * 1024, dir.open(name)?);
        let mut buf = Vec::new();
        let mut number = 0usize;
        loop {
            // A literal cannot span lines. Once no snippets are needed,
            // inspect and count whole groups of complete lines at a time.
            // Leave partial lines for the bounded reader below.
            if self.regex.is_none() && (!self.preview || self.out.rows.len() == MAX_ROWS) {
                let chunk = reader.fill_buf()?;
                if let Some(end) = chunk.iter().rposition(|b| *b == b'\n') {
                    let bytes = &chunk[..=end];
                    if bytes.contains(&0) {
                        self.out.rows.truncate(first_row);
                        self.out.binary += 1;
                        return Ok(());
                    }
                    let lines = std::str::from_utf8(bytes)
                        .with_context(|| format!("invalid UTF-8 after line {number}"))?;
                    if privacy::text(lines).is_err() {
                        self.out.rows.truncate(first_row);
                        self.out.protected += 1;
                        return Ok(());
                    }
                    matches += lines.matches(self.query).count() as u64;
                    number += bytes.iter().filter(|&&b| b == b'\n').count();
                    reader.consume(end + 1);
                    continue;
                }
            }
            buf.clear();
            let n = reader
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            if buf.contains(&0) {
                self.out.rows.truncate(first_row);
                self.out.binary += 1;
                return Ok(());
            }
            number += 1;
            ensure!(n as u64 <= MAX_LINE, "line {number} exceeds 8 MiB");
            let text = std::str::from_utf8(&buf)
                .with_context(|| format!("invalid UTF-8 on line {number}"))?;
            let line = text.trim_end_matches(['\n', '\r']);
            if privacy::text(line).is_err() {
                self.out.rows.truncate(first_row);
                self.out.protected += 1;
                return Ok(());
            }
            if !self.preview || self.out.rows.len() == MAX_ROWS {
                matches += self.regex.as_ref().map_or_else(
                    || line.matches(self.query).count(),
                    |re| re.find_iter(line).count(),
                ) as u64;
                continue;
            }
            let offsets: Box<dyn Iterator<Item = usize> + '_> = match &self.regex {
                Some(re) => Box::new(re.find_iter(line).map(|m| m.start())),
                None => Box::new(line.match_indices(self.query).map(|(i, _)| i)),
            };
            for offset in offsets {
                matches += 1;
                if self.out.rows.len() == MAX_ROWS {
                    continue;
                }
                let col = line[..offset].chars().count() + 1;
                let skip = col.saturating_sub(61);
                let mut chars = line.chars().skip(skip);
                let mut snippet = String::new();
                if skip > 0 {
                    snippet.push('…');
                }
                snippet.extend(chars.by_ref().take(180));
                if chars.next().is_some() {
                    snippet.push('…');
                }
                self.out
                    .rows
                    .push(json!({"path":path,"line":number,"column":col,"snippet":snippet}));
            }
        }
        self.out.total += matches;
        Ok(())
    }
}

pub fn glob(pattern: &str) -> Result<GlobMatcher> {
    ensure!(
        !pattern.is_empty()
            && !pattern.starts_with('/')
            && !pattern.contains(['\\', ':'])
            && !pattern.split('/').any(|p| p == ".."),
        "invalid relative glob"
    );
    Ok(GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()?
        .compile_matcher())
}
pub fn files(root: &Dir, pattern: &str, minimum: i64) -> Result<Value> {
    ensure!(minimum >= 0, "negative minBytes");
    let mut scan = Scan {
        query: "",
        regex: None,
        minimum: Some(minimum),
        matcher: glob(pattern)?,
        preview: false,
        ignores: vec![],
        out: Search::default(),
    };
    scan.walk(root, "", 0)?;
    Ok(Value::Array(scan.out.rows))
}

pub fn write_json(root: &Dir, name: &str, value: &Value) -> Result<()> {
    ensure!(
        name.ends_with(".json") && name.len() > 5 && !name.contains(['/', '\\', ':', '\0']),
        "expected a single .json filename"
    );
    privacy::value(value)?;
    create(root, name, &serde_json::to_vec(value)?)
}
pub fn create(root: &Dir, name: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    ensure!(
        checked_parts(name)?.len() == 1 && !name.ends_with([' ', '.']),
        "expected one filename"
    );

    privacy::text(std::str::from_utf8(bytes)?)?;
    publish(root, name, |file| file.write_all(bytes))
}

pub(crate) fn nonce() -> Result<u128> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(u128::from_ne_bytes(bytes))
}

// Only link complete files. The trusted directory prevents other actors
// from swapping staging entries. Never fall back to a destructive rename.
fn publish(
    root: &Dir,
    name: &str,
    write: impl FnOnce(&mut cap_std::fs::File) -> std::io::Result<()>,
) -> Result<()> {
    let nonce = nonce()?;
    let staging = format!(".jialat-stage-{nonce:032x}");
    let mut opt = cap_std::fs::OpenOptions::new();
    opt.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opt.mode(0o600);
    }
    let mut file = root.open_with(&staging, &opt)?;
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| root.hard_link(&staging, root, name));
    // Publication is the commit point. A cleanup error must not make a
    // successful write look retryable.
    let _ = root.remove_file(&staging);
    Ok(result?)
}

#[cfg(test)]
#[test]
fn interrupted_write_never_publishes_a_prefix() {
    use std::io::{Error, Write};
    let nonce = nonce().unwrap();
    let path = std::env::temp_dir().join(format!("jialat-write-{nonce:032x}"));
    std::fs::create_dir(&path).unwrap();
    let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority()).unwrap();
    let result = publish(&dir, "report.json", |file| {
        file.write_all(b"partial")?;
        assert!(!dir.exists("report.json"));
        Err(Error::other("simulated interruption"))
    });
    assert!(result.is_err());
    assert_eq!(dir.entries().unwrap().count(), 0);
    drop(dir);
    std::fs::remove_dir(path).unwrap();
}

fn stat_entry(dir: &Dir, name: &str, path: &str) -> Result<Value> {
    let meta = dir.symlink_metadata(name)?;
    ensure!(
        !meta.is_symlink() && (meta.is_file() || meta.is_dir()),
        "link or special file rejected: {path}"
    );
    Ok(
        json!({"path":path,"bytes":if meta.is_file(){i64::try_from(meta.len())?}else{0},"directory":meta.is_dir()}),
    )
}

pub fn stat(root: &Dir, path: &str) -> Result<Value> {
    let parts = checked_parts(path)?;
    let (name, parent) = parts.split_last().unwrap();
    stat_entry(&directory(root, parent)?, name, path)
}
fn absent(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|x| x.kind() == std::io::ErrorKind::NotFound)
}
pub fn exists(root: &Dir, path: &str) -> Result<bool> {
    match stat(root, path) {
        Ok(_) => Ok(true),
        Err(e) if absent(&e) => Ok(false),
        Err(e) => Err(e),
    }
}
pub enum Wait<'a> {
    File(i64),
    Text(&'a str),
}

pub fn wait(
    root: &Dir,
    path: &str,
    condition: Wait<'_>,
    until: std::time::Instant,
) -> Result<bool> {
    use std::time::{Duration, Instant};
    let parts = checked_parts(path)?;
    let (file, parent) = parts.split_last().unwrap();
    match condition {
        Wait::File(min) => ensure!(min >= 0, "negative minBytes"),
        Wait::Text(marker) => {
            ensure!(
                !marker.is_empty() && marker.len() <= 4096,
                "expected a marker of 1 to 4096 bytes"
            );
            privacy::text(marker)?;
        }
    }
    let check = || -> Result<bool> {
        // Reopen on each poll so replacement and rotation are visible.
        let dir = directory(root, parent)?;
        match condition {
            Wait::File(min) => {
                let meta = dir.symlink_metadata(file)?;
                ensure!(
                    meta.is_file() && !meta.is_symlink(),
                    "expected regular file"
                );
                Ok(meta.len() >= min as u64)
            }
            Wait::Text(marker) => {
                let data = load(&dir, file, 4 * 1024 * 1024)?;
                let text = std::str::from_utf8(&data)?;
                privacy::text(text)?;
                Ok(text.contains(marker))
            }
        }
    };
    let mut delay = Duration::from_millis(50);
    loop {
        match check() {
            Ok(true) => return Ok(true),
            Ok(false) => (),
            Err(e) if absent(&e) => (),
            Err(e) => return Err(e),
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        std::thread::sleep(delay.min(left));
        delay = (delay * 2).min(Duration::from_secs(1));
    }
}

pub fn list(root: &Dir, path: &str) -> Result<Value> {
    let dir = if path == "." {
        root.try_clone()?
    } else {
        directory(root, &checked_parts(path)?)?
    };
    let mut rows = vec![];
    for entry in dir.entries()? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("non-UTF8 filename"))?;
        if metadata_name(&name) || kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
            continue;
        }
        if privacy::protected(&name) || privacy::sensitive(&name) {
            continue;
        }
        let full = if path == "." {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        rows.push(stat_entry(&dir, &name, &full)?);
    }
    rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(Value::Array(rows))
}

pub fn instructions(root: &Dir, target: &str) -> Result<Value> {
    let parts = checked_parts(target)?;
    let mut rows = vec![];
    for depth in 0..parts.len() {
        let mut file = parts[..depth].to_vec();
        file.push("AGENTS.md");
        let path = file.join("/");
        match stat(root, &path) {
            Ok(row) if row["directory"] == false => {
                rows.push(json!({"path":path,"bytes":row["bytes"]}))
            }
            Ok(_) => (),
            Err(e) if absent(&e) => (),
            Err(e) => return Err(e),
        }
    }
    Ok(Value::Array(rows))
}

pub fn projects(root: &Dir, under: &str) -> Result<Value> {
    let prefix = if under == "." {
        String::new()
    } else {
        directory(root, &checked_parts(under)?)?;
        format!("{under}/")
    };
    let manifests=files(root,"**/{Cargo.toml,package.json,pyproject.toml,go.mod,pom.xml,build.gradle,build.gradle.kts,*.csproj,*.fsproj,deno.json,composer.json}",0)?;
    let mut results = vec![];
    for row in manifests.as_array().unwrap() {
        let path = row["path"].as_str().unwrap();
        if !path.starts_with(&prefix) {
            continue;
        }
        let mut actions = vec![];
        let adapter = match path.rsplit('/').next().unwrap() {
            "Cargo.toml" => "cargo",
            "package.json" => {
                let pkg: Value = crate::json::parse(read(root, path)?.as_bytes())
                    .with_context(|| format!("invalid {path}"))?;
                if let Some(scripts) = pkg.get("scripts").and_then(Value::as_object) {
                    actions.extend(
                        scripts
                            .iter()
                            .filter(|(_, v)| v.is_string())
                            .map(|(k, _)| k.clone()),
                    );
                }
                "npm"
            }
            "pyproject.toml" => "python",
            "go.mod" => "go",
            "pom.xml" => "maven",
            "build.gradle" | "build.gradle.kts" => "gradle",
            "deno.json" => "deno",
            "composer.json" => "composer",
            _ => "dotnet",
        };
        results.push(json!({"path":path,"adapter":adapter,"actions":actions}));
    }
    Ok(Value::Array(results))
}

// Keep only the requested range or a bounded rolling tail. Preserve CRLF.
pub fn excerpt(root: &Dir, path: &str, first: i64, last: Option<i64>) -> Result<Value> {
    use std::collections::VecDeque;
    ensure!(
        first > 0 && last.is_none_or(|end| end >= first),
        "expected positive line bounds in order"
    );
    let parts = checked_parts(path)?;
    let (file, parent) = parts.split_last().unwrap();
    let dir = directory(root, parent)?;
    let meta = dir.symlink_metadata(file)?;
    ensure!(
        meta.is_file() && !meta.is_symlink(),
        "expected a regular file"
    );
    let mut reader = BufReader::new(dir.open(file)?);
    let mut lines = VecDeque::new();
    let mut number = 0i64;
    let mut bytes = 0usize;
    // Read through the end before releasing any range. A credential label
    // or private key marker may be outside the lines requested by the script.
    ensure!(meta.len() <= MAX_FILE, "excerpt exceeds 128 MiB");
    let mut scanned = 0u64;
    loop {
        let mut line = String::new();
        let size = reader
            .by_ref()
            .take(8 * 1024 * 1024 + 1)
            .read_line(&mut line)?;
        if size == 0 {
            break;
        }
        ensure!(size <= 8 * 1024 * 1024, "line exceeds 8 MiB");
        scanned += size as u64;
        ensure!(scanned <= MAX_FILE, "excerpt exceeds 128 MiB");
        privacy::text(&line)?;
        if last.is_some_and(|end| number >= end) {
            continue;
        }
        number += 1;
        if last.is_some() && number < first {
            continue;
        }
        bytes += size;
        lines.push_back(line);
        if last.is_none() && lines.len() as i64 > first {
            bytes -= lines.pop_front().unwrap().len();
        }
        ensure!(bytes <= MAX_FILE as usize, "excerpt exceeds 128 MiB");
    }
    let start = if last.is_some() {
        first
    } else {
        number + 1 - lines.len() as i64
    };
    let text: String = lines.into_iter().collect();
    Ok(json!({"path":path,"first":start,"text":text}))
}
