use crate::{json, module, privacy, syntax, toolkit};
use anyhow::{bail, ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    time::Duration,
};

pub fn stdin() -> Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .take((16 << 20) + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= 16 << 20, "stdin exceeds 16 MiB");
    privacy::external(&text)?;
    Ok(text)
}

pub fn input(method: &str, text: &str) -> Result<Value> {
    if method == "text" {
        return Ok(Value::String(text.into()));
    }
    let mut rows = Vec::new();
    if method == "csv" {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(text.as_bytes());
        let mut fields = 0;
        for row in reader.records() {
            let row = row.context("invalid CSV")?;
            fields += row.len();
            ensure!(fields <= 1_000_000, "too many CSV fields");
            rows.push(Value::Array(row.iter().map(Value::from).collect()));
        }
    } else {
        for (index, line) in text.lines().enumerate() {
            ensure!(index < 100_000, "too many JSON lines");
            let row = json::parse(line.as_bytes())
                .map_err(|_| anyhow::anyhow!("invalid JSON at line {}", index + 1))?;
            privacy::external_value(&row)?;
            rows.push(row);
        }
    }
    let value = Value::Array(rows);
    privacy::external_value(&value)?;
    Ok(value)
}

pub struct Web {
    pub hash: String,
    routes: BTreeMap<String, String>,
    timeout: Duration,
}

impl Web {
    pub fn load(path: &str, millis: u64) -> Result<Self> {
        ensure!((1..=600000).contains(&millis), "invalid web timeout");
        let (spec, hash) = module::read(path)?;
        let routes: BTreeMap<String, String> =
            serde_json::from_value(spec).context("expected a web route map")?;
        ensure!(
            (1..=128).contains(&routes.len()),
            "expected 1 to 128 web routes"
        );
        for (key, url) in &routes {
            ensure!(
                !key.is_empty()
                    && key.len() <= 128
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "invalid web route name"
            );
            let uri = url
                .parse::<ureq::http::Uri>()
                .context("invalid web route URL")?;
            let host = uri.host().context("missing web route host")?;
            let local = matches!(host, "127.0.0.1" | "[::1]");
            ensure!(
                uri.scheme_str() == Some("https") || (local && uri.scheme_str() == Some("http")),
                "expected HTTPS or loopback HTTP"
            );
            ensure!(
                !uri.authority().unwrap().as_str().contains('@') && !url.contains('#'),
                "invalid web route authority or fragment"
            );
        }
        // Use the same TLS provider on the standalone and musl builds.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        Ok(Self {
            hash,
            routes,
            timeout: Duration::from_millis(millis),
        })
    }

    fn request(&self, url: &str, call: Option<&crate::parallel::Call>) -> Result<String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(self.timeout))
            .build()
            .into();
        if let Some(call) = call {
            call.dispatch()?;
        }
        let mut response = agent
            .get(url)
            .call()
            .map_err(|_| anyhow::anyhow!("web request failed"))?;
        if let Some(call) = call {
            call.replied();
        }
        ensure!(
            response.status().as_u16() == 200,
            "web status {}",
            response.status().as_u16()
        );
        let bytes = response
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_vec()
            .map_err(|_| anyhow::anyhow!("incomplete web response or over 1 MiB"))?;
        let text = String::from_utf8(bytes).context("expected UTF-8 web response")?;
        privacy::external(&text)?;
        Ok(text)
    }

    pub fn read(&self, route: &str) -> Result<String> {
        self.request(self.url(route)?, None)
    }

    pub fn url(&self, route: &str) -> Result<&str> {
        self.routes
            .get(route)
            .map(String::as_str)
            .context("unknown web route")
    }

    pub fn parallel_read(&self, route: &str, call: &crate::parallel::Call) -> Result<String> {
        self.request(self.url(route)?, Some(call))
    }

    pub fn fetch_all(&self, routes: &[Value], workers: i64, cap: Option<usize>) -> Result<Value> {
        ensure!(
            (1..=8).contains(&workers) && routes.len() <= 16,
            "expected 1 to 8 workers and up to 16 routes"
        );
        let urls = routes
            .iter()
            .map(|key| {
                self.routes
                    .get(key.as_str().context("expected route name")?)
                    .context("unknown web route")
            })
            .collect::<Result<Vec<_>>>()?;
        let output = crate::parallel::run(
            urls.len(),
            (workers as usize).min(cap.unwrap_or(8)),
            |i, call| {
                let text = self.request(urls[i], Some(call))?;
                let value = json::parse(text.as_bytes()).context("invalid JSON response")?;
                privacy::external_value(&value)?;
                Ok(value)
            },
        )?;
        Ok(Value::Array(output))
    }
}

pub fn expand(root: &str, source: &str) -> Result<String> {
    privacy::path(root)?;
    let mut loader = Loader {
        dir: Dir::open_ambient_dir(root, cap_std::ambient_authority())?,
        active: BTreeSet::new(),
        loaded: BTreeSet::new(),
        bytes: source.len(),
    };
    loader.expand(source)
}

struct Loader {
    dir: Dir,
    active: BTreeSet<String>,
    loaded: BTreeSet<String>,
    bytes: usize,
}

impl Loader {
    fn expand(&mut self, source: &str) -> Result<String> {
        ensure!(self.bytes <= 256 * 1024, "combined source exceeds 256 KiB");
        let mut result = String::new();
        for line in source.lines() {
            if let Some(raw) = line.trim().strip_prefix("import ") {
                let path: String =
                    serde_json::from_str(raw).context("expected import \"library.jlt\"")?;
                ensure!(path.ends_with(".jlt"), "expected a .jlt library");
                toolkit::checked_parts(&path)?;
                if self.loaded.contains(&path) {
                    continue;
                }
                ensure!(
                    self.active.len() < 16 && self.loaded.len() + self.active.len() < 64,
                    "too many imports"
                );
                ensure!(self.active.insert(path.clone()), "circular import");
                let file =
                    toolkit::bounded_document(&self.dir, &path, (256 * 1024 - self.bytes) as u64)?;
                ensure!(file.hidden.is_empty(), "redacted library source");
                self.bytes += file.text.len();
                let library = self.expand(&file.text)?;
                let checked = syntax::parse(
                    &format!("{library}\nfunction _libraryCheck() {{ return true }}"),
                    false,
                )?;
                if checked.permissions.is_some() || checked.items.iter().any(|item| item.task) {
                    bail!("a library may contain only types, functions and imports");
                }
                self.active.remove(&path);
                self.loaded.insert(path);
                result.push_str(&library);
            } else {
                result.push_str(line);
                result.push('\n');
            }
        }
        Ok(result)
    }
}
