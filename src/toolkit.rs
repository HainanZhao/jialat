use crate::privacy;
use anyhow::{anyhow, ensure, Context, Result};
use cap_std::fs::Dir;
use globset::{GlobBuilder, GlobMatcher};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::{json, Value};
use std::{
    io::{ErrorKind, Read},
    path::Path,
};

const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_ROWS: usize = 20;
// Bounds for a script that visits every match.
const MAX_HITS: usize = 100_000;
const MAX_HIT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SKIPS: usize = 10_000;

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
pub fn document(root: &Dir, path: &str) -> Result<privacy::View> {
    bounded_document(root, path, MAX_FILE)
}
pub(crate) fn bounded_document(root: &Dir, path: &str, limit: u64) -> Result<privacy::View> {
    let parts = checked_parts(path)?;
    let (file, parent) = parts.split_last().unwrap();
    let raw = String::from_utf8(load(&directory(root, parent)?, file, limit.min(MAX_FILE))?)?;
    privacy::screen(path, raw)
}

#[derive(Default)]
#[cfg_attr(any(windows, test), derive(serde::Serialize, serde::Deserialize))]
pub struct Search {
    pub total: u64,
    pub rows: Vec<Value>,
    pub binary: u64,
    pub invalid_utf8: u64,
    pub hidden_paths: u64,
    pub redactions: usize,
    pub protected: u64,
    // Every match with its whole line, present only when the script visits them.
    items: Vec<Value>,
    item_bytes: usize,
    all: std::rc::Rc<Value>,
    skipped: Vec<Value>,
    skip_overflow: bool,
}
impl Search {
    pub fn incomplete(&self) -> bool {
        self.protected != 0 || self.binary != 0 || self.invalid_utf8 != 0 || self.redactions != 0
    }
    pub fn summary(&self) -> Result<Value> {
        Ok(json!({
            "visibleMatches": i64::try_from(self.total)?,
            "complete": !self.incomplete(),
            "sensitiveSkipped": i64::try_from(self.protected)?,
            "binarySkipped": i64::try_from(self.binary)?,
            "invalidUtf8Skipped": i64::try_from(self.invalid_utf8)?,
            "redactions": i64::try_from(self.redactions)?,
        }))
    }
    pub fn exclusions(&self) -> Result<Value> {
        ensure!(
            !self.skip_overflow,
            "more than {MAX_SKIPS} skipped files. Narrow inFiles"
        );
        Ok(Value::Array(self.skipped.clone()))
    }
    pub fn examples(&self) -> Vec<&str> {
        self.skipped
            .iter()
            .take(3)
            .filter_map(|v| v["path"].as_str())
            .collect()
    }
    pub fn matches(&self) -> Result<std::rc::Rc<Value>> {
        ensure!(
            self.total <= MAX_HITS as u64,
            "search has {} matches, too many to visit. Narrow inFiles, or use count()",
            self.total
        );
        ensure!(
            self.item_bytes <= MAX_HIT_BYTES,
            "search results exceed 16 MiB. Narrow inFiles, or use count()"
        );
        ensure!(
            self.all.as_array().map(Vec::len) == Some(self.total as usize),
            "search results unavailable"
        );
        Ok(self.all.clone())
    }
}
// Keep regex limits identical for searches and in-memory line filters.
// A caller-supplied pattern must never be echoed in a parse error.
pub(crate) fn line_regex(query: &str) -> Result<regex::Regex> {
    ensure!(
        !query.is_empty() && !query.contains(['\n', '\r', '\0']),
        "expected nonempty single-line regex"
    );
    let expr = regex_syntax::Parser::new()
        .parse(query)
        .map_err(|_| anyhow::anyhow!("invalid regex"))?;
    ensure!(
        expr.properties().minimum_len().is_some_and(|n| n > 0),
        "regex must consume at least one character"
    );
    regex::RegexBuilder::new(query)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|_| anyhow::anyhow!("invalid or oversized regex"))
}

fn ignore_file(dir: &Dir, name: &str, prefix: &str) -> Result<Gitignore> {
    let text = String::from_utf8(load(dir, name, 1024 * 1024)?)?;
    privacy::external(&text)?;
    let mut builder = GitignoreBuilder::new(Path::new(prefix));
    for line in text.lines() {
        builder.add_line(None, line)?;
    }
    Ok(builder.build()?)
}

fn repository_exclude(root: &Dir) -> Result<Option<Gitignore>> {
    let mut dir = root.try_clone()?;
    // Only consult a repository-local rule file inside the granted root.
    // A worktree pointer or link can lead to metadata outside that root.
    for name in [".git", "info"] {
        match dir.symlink_metadata(name) {
            Ok(meta) if meta.is_dir() && !meta.is_symlink() => dir = dir.open_dir(name)?,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    match dir.symlink_metadata("exclude") {
        Ok(meta) if meta.is_file() && !meta.is_symlink() => {
            ignore_file(&dir, "exclude", "").map(Some)
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn search(
    root: &Dir,
    query: &str,
    pattern: &str,
    regex: bool,
    preview: bool,
    complete: bool,
) -> Result<Search> {
    ensure!(
        !query.is_empty() && !query.contains(['\n', '\r', '\0']),
        "expected nonempty single-line literal"
    );
    let regex = regex.then(|| line_regex(query)).transpose()?;
    let matcher = glob(pattern)?;
    let mut scan = Scan {
        query,
        regex,
        minimum: None,
        matcher,
        preview,
        complete,
        ignores: repository_exclude(root)
            .context("read repository exclusions")?
            .into_iter()
            .collect(),
        out: Search::default(),
    };
    scan.walk(root, "", 0)?;
    scan.out
        .skipped
        .sort_unstable_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let items = std::mem::take(&mut scan.out.items);
    scan.out.all = std::rc::Rc::new(Value::Array(items));
    Ok(scan.out)
}
struct Scan<'a> {
    query: &'a str,
    regex: Option<regex::Regex>,
    minimum: Option<i64>,
    matcher: GlobMatcher,
    preview: bool,
    complete: bool,
    ignores: Vec<Gitignore>,
    out: Search,
}
impl Scan<'_> {
    // Look only at entry names and types. Never open a protected file,
    // including ignore files, or propagate diagnostics from this walk.
    fn protected_match(
        &self,
        entry: &cap_std::fs::DirEntry,
        path: &str,
        depth: usize,
    ) -> Result<bool> {
        let pattern = self.matcher.glob().glob();
        if !pattern.contains('/') && !pattern.contains("**") {
            return Ok(false);
        }
        if depth > 128 {
            return Ok(true);
        }
        for child in entry.open_dir()?.entries()? {
            let child = child?;
            let ty = child.file_type()?;
            if ty.is_symlink() || !(ty.is_file() || ty.is_dir()) {
                continue;
            }
            let Ok(name) = child.file_name().into_string() else {
                return Ok(true);
            };
            if metadata_name(&name) {
                continue;
            }
            let child_path = format!("{path}/{name}");
            let relevant = if ty.is_dir() {
                self.protected_match(&child, &child_path, depth + 1)?
            } else {
                self.matcher.is_match(&child_path)
            };
            if relevant {
                return Ok(true);
            }
        }
        Ok(false)
    }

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
            if privacy::path(&name).is_err() {
                // repo.files omits protected paths without inspecting them.
                if self.minimum.is_none() {
                    let path = format!("{prefix}{name}");
                    let relevant = if ty.is_dir() {
                        self.protected_match(&e, &path, depth + 1).unwrap_or(true)
                    } else {
                        self.matcher.is_match(&path)
                    };
                    if relevant {
                        self.out.protected += 1;
                        self.out.hidden_paths += 1;
                    }
                }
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
                self.ignores.push(
                    ignore_file(dir, rules, prefix).with_context(|| format!("{prefix}{rules}"))?,
                );
            }
        }
        if self.minimum.is_some()
            || self.complete
            || (self.preview && self.out.rows.len() < MAX_ROWS)
        {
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

    fn skip(&mut self, path: &str, category: &'static str, line: Option<usize>) {
        let mut safe = privacy::Blocked::new(category);
        safe.at(path);
        if safe.path.is_none() {
            self.out.hidden_paths += 1;
        } else if self.out.skipped.len() >= MAX_SKIPS {
            self.out.skip_overflow = true;
        } else {
            self.out
                .skipped
                .push(json!({"path":path,"category":category,"line":line}));
        }
    }

    // Screen the entire snapshot before matching. In particular, a private
    // key header or a multiline assignment can be outside the requested line.
    fn scan(&mut self, dir: &Dir, name: &str, path: &str) -> Result<()> {
        let data = load(dir, name, MAX_FILE)?;
        if data.contains(&0) {
            self.out.binary += 1;
            self.skip(path, "binary", None);
            return Ok(());
        }
        let Ok(text) = String::from_utf8(data) else {
            self.out.invalid_utf8 += 1;
            self.skip(path, "invalidUtf8", None);
            return Ok(());
        };
        let view = match privacy::screen(path, text) {
            Ok(view) => view,
            Err(error) if error.is::<privacy::Blocked>() => {
                self.out.protected += 1;
                let blocked = error.downcast_ref::<privacy::Blocked>().unwrap();
                self.skip(path, blocked.category, blocked.line);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        self.out.redactions += view.hidden.len();
        if !self.preview && !self.complete && self.regex.is_none() && view.hidden.is_empty() {
            self.out.total += view.text.matches(self.query).count() as u64;
            return Ok(());
        }
        let mut barriers = view.hidden.iter().peekable();
        let mut start = 0;
        for (index, raw) in view.text.split_inclusive('\n').enumerate() {
            ensure!(raw.len() <= 8 * 1024 * 1024, "line exceeds 8 MiB");
            let line = raw.trim_end_matches(['\n', '\r']);
            let mut left = 0;
            while let Some(span) = barriers.next_if(|s| s.start < start + raw.len()) {
                self.segment(path, index + 1, line, left, span.start - start);
                left = span.end - start;
            }
            self.segment(path, index + 1, line, left, line.len());
            start += raw.len();
        }
        Ok(())
    }

    // Match separate visible runs. The display marker is never searchable.
    fn segment(&mut self, path: &str, number: usize, line: &str, left: usize, right: usize) {
        let visible = &line[left..right];
        let mut record = |offset: usize| {
            self.out.total += 1;
            let shown = self.preview && self.out.rows.len() < MAX_ROWS;
            let kept = self.complete
                && self.out.total <= MAX_HITS as u64
                && self.out.item_bytes <= MAX_HIT_BYTES;
            if kept {
                self.out.item_bytes += line.len() + path.len() + 64;
            }
            // A partial list is unusable. Release it and keep counting for
            // previews and count(), without copying the over-budget line.
            let kept = kept && self.out.item_bytes <= MAX_HIT_BYTES;
            if !kept && !self.out.items.is_empty() {
                self.out.items = Vec::new();
            }
            if !shown && !kept {
                return;
            }
            let col = line[..left + offset].chars().count() + 1;
            if kept {
                self.out
                    .items
                    .push(json!({"path":path,"line":number,"column":col,"text":line}));
            }
            if !shown {
                return;
            }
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
        };
        if let Some(re) = &self.regex {
            for hit in re.find_iter(visible) {
                record(hit.start());
            }
        } else {
            for (offset, _) in visible.match_indices(self.query) {
                record(offset);
            }
        }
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
        complete: false,
        ignores: repository_exclude(root)
            .context("read repository exclusions")?
            .into_iter()
            .collect(),
        out: Search::default(),
    };
    scan.walk(root, "", 0)?;
    Ok(Value::Array(scan.out.rows))
}

pub(crate) fn output_name(name: &str, json: bool) -> Result<()> {
    if json {
        ensure!(
            name.ends_with(".json") && name.len() > 5 && !name.contains(['/', '\\', ':', '\0']),
            "expected a single .json filename"
        );
    }
    ensure!(
        checked_parts(name)?.len() == 1 && !name.ends_with([' ', '.']),
        "expected one filename"
    );
    Ok(())
}
pub fn write_json(root: &Dir, name: &str, value: &Value, sources: &privacy::Trace) -> Result<()> {
    output_name(name, true)?;
    sources.value(value)?;
    let bytes = serde_json::to_vec(value)?;
    if let Err(err) = privacy::text(std::str::from_utf8(&bytes)?) {
        let mut check = value.clone();
        if !sources.hide_checked(&mut check) {
            return Err(err);
        }
        privacy::text(&serde_json::to_string(&check)?)?;
    }
    write_bytes(root, name, &bytes)
}
pub fn create(root: &Dir, name: &str, bytes: &[u8], sources: &privacy::Trace) -> Result<()> {
    output_name(name, false)?;

    let text = std::str::from_utf8(bytes)?;
    sources.text(text)?;
    write_bytes(root, name, bytes)
}
pub(crate) fn write_bytes(root: &Dir, name: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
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
    stage(root, write, |staging| root.hard_link(staging, root, name))
}

pub(crate) fn stage(
    root: &Dir,
    write: impl FnOnce(&mut cap_std::fs::File) -> std::io::Result<()>,
    commit: impl FnOnce(&str) -> std::io::Result<()>,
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
    let result = result.and_then(|()| commit(&staging));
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
                privacy::file(path, text)?;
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
                let pkg: Value = crate::json::parse(document(root, path)?.text.as_bytes())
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
    let view = document(root, path)?;
    let mut lines = VecDeque::new();
    let mut number = 0i64;
    for line in view.text.split_inclusive('\n') {
        ensure!(line.len() <= 8 * 1024 * 1024, "line exceeds 8 MiB");
        if last.is_some_and(|end| number >= end) {
            break;
        }
        number += 1;
        if last.is_some() && number < first {
            continue;
        }
        lines.push_back(line);
        if last.is_none() && lines.len() as i64 > first {
            lines.pop_front();
        }
    }
    let start = if last.is_some() {
        first
    } else {
        number + 1 - lines.len() as i64
    };
    let text: String = lines.into_iter().collect();
    Ok(json!({"path":path,"first":start,"text":text,"redactions":view.hidden.len()}))
}
