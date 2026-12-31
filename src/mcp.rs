// A fresh stdio process per public call. Never replay a tool request or
// return provider text, stderr, schema descriptions or RPC error payloads.
use crate::{
    adapters,
    catalog::EffectContract,
    limits,
    module::{self, Method, Module},
    permissions::Policy,
    process,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, ChildStdout},
    sync::Arc,
};

pub(crate) const VERSION: &str = "2026-07-28";
const MAX_FRAME: usize = 1024 * 1024;
mod import;
pub use import::import;

// Only a validated error reply followed by EOF and a clean process exit
// can reach a script's Err arm. All transport failures stay in anyhow.
pub enum Reply {
    Value(Value),
    ToolError,
}

impl Reply {
    pub fn require_value(self) -> Result<Value> {
        match self {
            Self::Value(v) => Ok(v),
            Self::ToolError => bail!("MCP tool failed"),
        }
    }
}

pub struct Binding {
    pub(crate) binding_hash: String,
    effects: BTreeMap<String, EffectContract>,
    providers: Vec<Provider>,
    timeout: u64,
}

struct Provider {
    program: String,
    args: Vec<String>,
    tools: BTreeMap<String, String>,
}

impl Binding {
    pub fn load(contract: &Module, path: &str, required: &Policy, timeout: u64) -> Result<Self> {
        ensure!((1..=600000).contains(&timeout), "invalid MCP timeout");
        let (mut v, binding_hash) = module::read(path)?;
        // Read annotations only from the host binding, never from discovery.
        // The hash above covers the original bytes, including these annotations.
        let annotations = v.as_object_mut().and_then(|obj| obj.remove("effects"));
        let mut providers = Vec::new();
        if let Some(list) = v.get("providers") {
            module::closed(&v, &["moduleHash", "protocolVersion", "providers"])?;
            providers = Provider::list(list)?;
        } else {
            module::closed(
                &v,
                &["moduleHash", "program", "args", "tools", "protocolVersion"],
            )?;
            providers.push(Provider::parse(&v)?);
        }
        ensure!(
            v["moduleHash"] == contract.hash,
            "MCP contract hash mismatch"
        );
        ensure!(
            v["protocolVersion"] == VERSION,
            "unsupported MCP protocol version"
        );
        for provider in &providers {
            ensure!(
                provider
                    .tools
                    .keys()
                    .all(|key| contract.methods.contains_key(key)),
                "unknown module route"
            );
        }
        for key in contract.methods.keys() {
            let count = providers
                .iter()
                .filter(|p| p.tools.contains_key(key))
                .count();
            ensure!(count <= 1, "ambiguous MCP route");
            ensure!(
                count == 1 || !required.contains(&format!("{}.{key}", contract.alias)),
                "missing approved MCP route"
            );
        }
        let mut effects = BTreeMap::new();
        if let Some(annotations) = annotations {
            for (method, value) in annotations
                .as_object()
                .context("expected MCP effects object")?
            {
                ensure!(
                    providers.iter().any(|p| p.tools.contains_key(method)),
                    "MCP effect requires a bound route"
                );
                ensure!(value.is_string(), "expected MCP effect string");
                let effect = serde_json::from_value(value.clone()).map_err(|_| {
                    anyhow::anyhow!("expected read, repeatableRead, change or unknown MCP effect")
                })?;
                effects.insert(format!("{}.{method}", contract.alias), effect);
            }
        }
        Ok(Self {
            binding_hash,
            effects,
            providers,
            timeout,
        })
    }

    pub fn effect(&self, key: &str) -> EffectContract {
        self.effects.get(key).copied().unwrap_or_default()
    }

    pub fn programs(&self) -> impl Iterator<Item = &str> {
        self.providers.iter().map(|p| p.program.as_str())
    }

    pub fn call(
        &self,
        method: &str,
        spec: &'static Method,
        arguments: Value,
        parallel: Option<crate::parallel::Call>,
    ) -> Result<Reply> {
        let provider = self
            .providers
            .iter()
            .find(|p| p.tools.contains_key(method))
            .context("missing approved MCP route")?;
        provider.call(method, spec, arguments, self.timeout, parallel)
    }
}

impl Provider {
    fn list(list: &Value) -> Result<Vec<Self>> {
        let list = list.as_array().context("expected MCP provider list")?;
        ensure!(
            (1..=128).contains(&list.len()),
            "expected 1 to 128 providers"
        );
        list.iter()
            .map(|item| {
                module::closed(item, &["program", "args", "tools"])?;
                Self::parse(item)
            })
            .collect()
    }

    fn parse(v: &Value) -> Result<Self> {
        let program = v["program"]
            .as_str()
            .context("expected MCP executable")?
            .to_owned();
        adapters::executable(&program)?;
        let args: Vec<String> =
            serde_json::from_value(v["args"].clone()).context("invalid MCP arguments")?;
        let tools: BTreeMap<String, String> =
            serde_json::from_value(v["tools"].clone()).context("invalid MCP routes")?;
        let mut targets = BTreeSet::new();
        for (key, target) in &tools {
            module::ident(key, false)?;
            ensure!(
                (1..=128).contains(&target.len())
                    && target
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    && targets.insert(target),
                "invalid or duplicate MCP target"
            );
        }
        Ok(Self {
            program,
            args,
            tools,
        })
    }

    fn call(
        &self,
        method: &str,
        spec: &'static Method,
        arguments: Value,
        timeout: u64,
        parallel: Option<crate::parallel::Call>,
    ) -> Result<Reply> {
        let target = self
            .tools
            .get(method)
            .context("missing approved MCP route")?
            .clone();
        crate::json::bounded(&arguments, 256 * 1024)?;
        let mut cmd = process::command(&self.program);
        cmd.args(&self.args);
        let ticket = match parallel {
            Some(call) => Ticket::Parallel(call),
            None => Ticket::Serial(limits::discover()),
        };
        process::exchange(cmd, timeout, move |input, output| {
            let mut peer = Peer {
                ticket,
                input,
                output: BufReader::new(output),
                id: 0,
                remaining: 4 * MAX_FRAME,
            };
            peer.discover(&target, spec)?;
            let params = json!({"name":target,"arguments":arguments});
            let mut result = peer.request("tools/call", params)?;
            match &peer.ticket {
                Ticket::DiscoveryOnly => bail!("unexpected MCP dispatch during import"),
                Ticket::Serial(_) => limits::received_reply(),
                Ticket::Parallel(call) => call.replied(),
            }
            let failure = match result.get("isError") {
                None => false,
                Some(flag) => flag.as_bool().context("invalid MCP error flag")?,
            };
            let reply = if failure {
                crate::privacy::external_value(&result)?;
                let content = result["content"]
                    .as_array()
                    .context("invalid MCP error content")?;
                ensure!(
                    !content.is_empty()
                        && content
                            .iter()
                            .all(|item| item["type"] == "text" && item["text"].is_string()),
                    "invalid MCP error content"
                );
                ensure!(
                    result.get("structuredContent").is_none_or(Value::is_object),
                    "invalid MCP error data"
                );
                Reply::ToolError
            } else {
                Reply::Value(
                    result
                        .get_mut("structuredContent")
                        .context("missing MCP structured content")?
                        .take(),
                )
            };
            drop(peer.input);
            ensure!(
                peer.output.fill_buf()?.is_empty(),
                "unexpected trailing MCP output"
            );
            Ok(reply)
        })
    }
}

enum Ticket {
    DiscoveryOnly,
    Serial(Arc<()>),
    Parallel(crate::parallel::Call),
}

struct Peer {
    ticket: Ticket,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
    remaining: usize,
}

impl Peer {
    fn request(&mut self, method: &str, mut params: Value) -> Result<Value> {
        self.id += 1;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion":VERSION,
            "io.modelcontextprotocol/clientInfo":{"name":"jialat","version":env!("CARGO_PKG_VERSION")},
            "io.modelcontextprotocol/clientCapabilities":{}
        });
        let request = json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params});
        let frame = crate::json::bounded(&request, MAX_FRAME)?;
        if method == "tools/call" {
            match &self.ticket {
                Ticket::DiscoveryOnly => bail!("tool dispatch disabled during import"),
                Ticket::Serial(ticket) => limits::dispatch(ticket)?,
                Ticket::Parallel(call) => call.dispatch()?,
            }
        }
        writeln!(self.input, "{frame}")?;
        self.input.flush()?;
        let mut frame = Vec::new();
        let limit = self.remaining.min(MAX_FRAME);
        (&mut self.output)
            .take(limit as u64 + 1)
            .read_until(b'\n', &mut frame)?;
        ensure!(frame.len() <= limit, "MCP response exceeds budget");
        ensure!(frame.last() == Some(&b'\n'), "incomplete MCP response");
        self.remaining -= frame.len();
        let mut response =
            crate::json::parse(&frame).map_err(|_| anyhow::anyhow!("invalid MCP JSON"))?;
        ensure!(
            response["jsonrpc"] == "2.0"
                && response["id"].as_u64() == Some(self.id)
                && response.get("method").is_none()
                && (response.get("result").is_some() ^ response.get("error").is_some()),
            "invalid MCP response envelope"
        );
        ensure!(response.get("error").is_none(), "MCP RPC error");
        let result = response["result"].take();
        match result["resultType"].as_str() {
            Some("complete") => Ok(result),
            Some("input_required") => bail!("MCP input required"),
            _ => bail!("unsupported MCP result"),
        }
    }

    fn discover(&mut self, target: &str, spec: &Method) -> Result<()> {
        let mut found = false;
        self.list(|name, tool| {
            if name == target {
                for (key, want) in [
                    ("inputSchema", &spec.input_schema),
                    ("outputSchema", &spec.output_schema),
                ] {
                    let schema = tool.get_mut(key).context("missing MCP schema")?;
                    normalize(schema, 0)?;
                    ensure!(schema == want, "MCP schema mismatch");
                }
                found = true;
            }
            Ok(())
        })?;
        ensure!(found, "missing MCP tool");
        Ok(())
    }

    fn list(&mut self, mut visit: impl FnMut(&str, &mut Value) -> Result<()>) -> Result<()> {
        let mut params = json!({});
        let mut cursors = BTreeSet::new();
        let mut names = BTreeSet::new();
        for _ in 0..32 {
            let mut page = self.request("tools/list", params)?;
            let tools = page["tools"]
                .as_array_mut()
                .context("invalid MCP tool list")?;
            for tool in tools {
                let name = tool["name"]
                    .as_str()
                    .context("invalid MCP tool name")?
                    .to_owned();
                ensure!(
                    (1..=128).contains(&name.len())
                        && names.len() < 4096
                        && names.insert(name.clone()),
                    "duplicate or invalid MCP tool"
                );
                visit(&name, tool)?;
            }
            let Some(next) = page.get("nextCursor") else {
                return Ok(());
            };
            let cursor = next.as_str().context("invalid MCP cursor")?;
            ensure!(
                (1..=4096).contains(&cursor.len()) && cursors.insert(cursor.to_owned()),
                "invalid or repeated MCP cursor"
            );
            params = json!({"cursor":cursor});
        }
        bail!("too many MCP discovery pages")
    }
}

// Remove documentation at schema nodes only. Fields named title or
// description remain part of the contract, as do all validation constraints.
fn normalize(schema: &mut Value, depth: usize) -> Result<()> {
    ensure!(depth <= 24, "MCP schema too deep");
    let obj = schema.as_object_mut().context("invalid MCP schema")?;
    for key in ["title", "description"] {
        if obj.get(key).is_some_and(Value::is_string) {
            obj.remove(key);
        }
    }
    if let Some(names) = obj.get_mut("required") {
        let names = names
            .as_array_mut()
            .context("invalid MCP required fields")?;
        ensure!(
            names.iter().all(Value::is_string),
            "invalid MCP required fields"
        );
        names.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    if let Some(props) = obj.get_mut("properties") {
        for field in props
            .as_object_mut()
            .context("invalid MCP properties")?
            .values_mut()
        {
            normalize(field, depth + 1)?;
        }
    }
    if let Some(items) = obj.get_mut("items") {
        normalize(items, depth + 1)?;
    }
    Ok(())
}
