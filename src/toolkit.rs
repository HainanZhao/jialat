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
pub fn read(root: &Dir, path: &str) -> Result<String> {
    let mut parts = path.split('/').peekable();
    let mut current = root.try_clone()?;
    while let Some(part) = parts.next() {
        ensure!(
            !matches!(part, "" | "." | "..")
                && !metadata_name(part)
                && !part.contains(['\\', ':', '\0']),
            "invalid relative path '{path}'"
        );
        let meta = current.symlink_metadata(part)?;
        ensure!(!meta.is_symlink(), "symbolic link rejected: {path}");
        if parts.peek().is_none() {
            return Ok(String::from_utf8(load(&current, part, MAX_FILE)?)?);
        }
        ensure!(meta.is_dir(), "expected directory");
        current = current.open_dir(part)?;
    }
    Err(anyhow!("empty path"))
}

#[derive(Default)]
pub struct Search {
    pub total: u64,
    pub rows: Vec<Value>,
    pub binary: u64,
}
pub fn search(root: &Dir, query: &str, pattern: &str, preview: bool) -> Result<Search> {
    ensure!(
        !query.is_empty() && !query.contains(['\n', '\r', '\0']),
        "expected nonempty single-line literal"
    );
    let matcher = glob(pattern)?;
    let mut scan = Scan {
        query,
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
            if !self.preview || self.out.rows.len() == MAX_ROWS {
                matches += line.matches(self.query).count() as u64;
                continue;
            }
            for (offset, _) in line.match_indices(self.query) {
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

fn glob(pattern: &str) -> Result<GlobMatcher> {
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
    use std::io::Write;
    ensure!(
        name.ends_with(".json") && name.len() > 5 && !name.contains(['/', '\\', ':', '\0']),
        "expected a single .json filename"
    );
    let bytes = serde_json::to_vec(value)?;
    let mut opt = cap_std::fs::OpenOptions::new();
    opt.write(true).create_new(true);
    root.open_with(name, &opt)?.write_all(&bytes)?;
    Ok(())
}
