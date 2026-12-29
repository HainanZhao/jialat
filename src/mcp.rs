// A fresh stdio process per public call. Never replay a tool request or
// return provider text, stderr, schema descriptions or RPC error payloads.
use crate::{
    adapters,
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
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const VERSION: &str = "2026-07-28";
const MAX_FRAME: usize = 1024 * 1024;

pub struct Binding {
    program: String,
    args: Vec<String>,
    tools: BTreeMap<String, String>,
    timeout: u64,
}

impl Binding {
    pub fn load(contract: &Module, path: &str, required: &Policy, timeout: u64) -> Result<Self> {
        ensure!((1..=600000).contains(&timeout), "invalid MCP timeout");
        let (v, _) = module::read(path)?;
        module::closed(
            &v,
            &["moduleHash", "program", "args", "tools", "protocolVersion"],
        )?;
        ensure!(
            v["moduleHash"] == contract.hash,
            "MCP contract hash mismatch"
        );
        ensure!(
            v["protocolVersion"] == VERSION,
            "unsupported MCP protocol version"
        );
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
            ensure!(contract.methods.contains_key(key), "unknown module route");
            ensure!(
                (1..=128).contains(&target.len())
                    && target
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    && targets.insert(target),
                "invalid or duplicate MCP target"
            );
        }
        for key in contract.methods.keys() {
            ensure!(
                !required.contains(&format!("{}.{key}", contract.alias)) || tools.contains_key(key),
                "missing approved MCP route"
            );
        }
        Ok(Self {
            program,
            args,
            tools,
            timeout,
        })
    }

    pub fn call(&self, method: &str, spec: &'static Method, arguments: Value) -> Result<Value> {
        let target = self
            .tools
            .get(method)
            .context("missing approved MCP route")?
            .clone();
        crate::json::bounded(&arguments, 256 * 1024)?;
        let mut cmd = process::command(&self.program);
        cmd.args(&self.args);
        let sent = Arc::new(AtomicBool::new(false));
        let uncertain = sent.clone();
        let response = process::exchange(cmd, self.timeout, move |input, output| {
            let mut peer = Peer {
                input,
                output: BufReader::new(output),
                id: 0,
                remaining: 4 * MAX_FRAME,
            };
            peer.discover(&target, spec)?;
            let params = json!({"name":target,"arguments":arguments});
            sent.store(true, Ordering::Release);
            let mut result = peer.request("tools/call", params)?;
            let failure = match result.get("isError") {
                None => false,
                Some(flag) => flag.as_bool().context("invalid MCP error flag")?,
            };
            sent.store(false, Ordering::Release);
            ensure!(!failure, "MCP tool failed");
            let value = result
                .get_mut("structuredContent")
                .context("missing MCP structured content")?
                .take();
            drop(peer.input);
            ensure!(
                peer.output.fill_buf()?.is_empty(),
                "unexpected trailing MCP output"
            );
            Ok(value)
        });
        if response.is_err() && uncertain.load(Ordering::Acquire) {
            return response.context("MCP completion unknown; do not retry automatically");
        }
        response
    }
}

struct Peer {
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
        writeln!(self.input, "{}", crate::json::bounded(&request, MAX_FRAME)?)?;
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
                if name == target {
                    for (key, want) in [
                        ("inputSchema", &spec.input_schema),
                        ("outputSchema", &spec.output_schema),
                    ] {
                        let schema = tool.get_mut(key).context("missing MCP schema")?;
                        normalize(schema, 0)?;
                        ensure!(schema == want, "MCP schema mismatch");
                    }
                }
            }
            let Some(next) = page.get("nextCursor") else {
                ensure!(names.contains(target), "missing MCP tool");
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
