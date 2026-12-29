//! Stdio host for read-only agents. Every script runs in a fresh CLI child.
//! The client supplies source, never a path, grant, or command line.
use crate::{catalog, permissions, privacy, process};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};

const FRAME: u64 = 65536;
const VERSION: &str = "2025-11-25";

fn tools() -> Value {
    let mut list = vec![];
    for (name, description, fields, required) in [
        (
            "jialat_discover",
            "List available methods or look up one method and its types.",
            vec!["query"],
            vec![],
        ),
        (
            "jialat_plan",
            "Check JIALAT source without executing it. Review effects and limits.",
            vec!["source"],
            vec!["source"],
        ),
        (
            "jialat_run",
            "Execute the reviewed plan once by planId. Read-only. Replan if expired.",
            vec!["planId"],
            vec!["planId"],
        ),
    ] {
        let mut props = json!({});
        for key in fields {
            props[key] = json!({"type":"string"});
        }
        list.push(json!({"name":name,"description":description,"inputSchema":{
            "type":"object","properties":props,"required":required,"additionalProperties":false}}));
    }
    json!({"tools":list})
}

struct Host<'a> {
    root: &'a str,
    allow: &'a str,
    index: Value,
    pending: VecDeque<(String, String)>,
}

impl Host<'_> {
    fn call(&mut self, params: &Value) -> Result<(bool, String)> {
        let name = params["name"].as_str().context("missing tool")?;
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        let fields = args.as_object().context("expected arguments")?;
        if name == "jialat_discover" {
            if fields.is_empty() {
                return Ok((false, self.index.to_string()));
            }
            ensure!(fields.len() == 1, "expected query");
            let query = args["query"].as_str().context("expected query")?;
            let (group, method) = query.split_once('.').context("use group.method")?;
            ensure!(
                self.index[group]
                    .as_str()
                    .is_some_and(|s| s.split_whitespace().any(|n| n == method)),
                "method unavailable"
            );
            return Ok((false, catalog::discover(Some(query))?.to_string()));
        }
        let plan = name == "jialat_plan";
        ensure!(plan || name == "jialat_run", "unknown tool");
        ensure!(fields.len() == 1, "unexpected arguments");
        let exe = std::env::current_exe()?;
        let mut cmd = process::command(exe.to_str().context("expected UTF-8 path")?);
        cmd.args([
            if plan { "plan" } else { "run" },
            "-",
            "--isolated",
            "--root",
            self.root,
            "--allow",
            self.allow,
        ]);
        let source = if plan {
            args["source"]
                .as_str()
                .context("expected source")?
                .to_owned()
        } else {
            let id = args["planId"].as_str().context("missing planId")?;
            let Some(at) = self.pending.iter().position(|(saved, _)| saved == id) else {
                return Ok((
                    true,
                    "Unknown, expired or consumed planId. Plan again.".into(),
                ));
            };
            cmd.args(["--approve-plan", id]);
            self.pending.remove(at).unwrap().1
        };
        let output = process::capture_input(cmd, Some(source.as_bytes().to_vec()), 35000, 8192)?;
        ensure!(!output.timeout && output.complete, "incomplete response");
        let failed = output.code != 0;
        let mut data = crate::json::parse(if failed {
            &output.stderr
        } else {
            &output.stdout
        })?;
        if plan && !failed {
            let id = data["planId"]
                .as_str()
                .context("missing plan ID")?
                .to_owned();
            self.pending.retain(|(saved, _)| saved != &id);
            if self.pending.len() == 8 {
                self.pending.pop_front();
            }
            self.pending.push_back((id, source));
            // CLI hosts see all fingerprints. The agent needs one handle.
            data.as_object_mut()
                .unwrap()
                .retain(|key, _| !key.ends_with("Hash"));
        }
        Ok((failed, data.to_string()))
    }

    fn reply(&mut self, request: Value, initialized: &mut bool) -> Option<Value> {
        let id = request.get("id")?;
        let error =
            |code, msg: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}});
        if !(id.is_i64() || id.is_string()) || request["jsonrpc"] != "2.0" {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
            );
        }
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") if !*initialized => {
                *initialized = true;
                let version = match params["protocolVersion"].as_str() {
                    Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18")) => v,
                    _ => VERSION,
                };
                json!({"protocolVersion":version,"capabilities":{"tools":{}},
                       "serverInfo":{"name":"jialat","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => json!({}),
            _ if !*initialized => return Some(error(-32600, "Initialize first")),
            Some("tools/list") => tools(),
            Some("tools/call") => {
                let (failed, text) = match self.call(params) {
                    Ok(pair) => pair,
                    Err(e) if e.is::<crate::limits::LaunchLimit>() => {
                        (true, "Session process limit reached".into())
                    }
                    Err(_) => (
                        true,
                        "Invalid tool arguments or no complete response".into(),
                    ),
                };
                json!({"isError":failed,"content":[{"type":"text","text":text}]})
            }
            _ => return Some(error(-32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub fn serve(args: &[String]) -> Result<()> {
    let [a, root, b, allow] = args else {
        anyhow::bail!("expected --root DIR --allow LIST")
    };
    ensure!(
        a == "--root" && b == "--allow" && !root.starts_with("--"),
        "expected --root DIR --allow LIST"
    );
    privacy::path(root)?;
    ensure!(std::path::Path::new(root).is_dir(), "expected workspace");
    permissions::check_host(Some(allow), &Default::default())?;
    let mut filter = "text,json".to_owned();
    if allow != "none" {
        ensure!(
            allow.split(',').all(|key| key.starts_with("repo.")),
            "MCP requires explicit repo methods"
        );
        filter.push(',');
        filter.push_str(allow);
        if allow.split(',').any(|key| key == "repo.read") {
            filter.push_str(",repo.json");
        }
    }
    let mut host = Host {
        root,
        allow,
        index: catalog::index(Some(&filter))?,
        pending: VecDeque::new(),
    };
    let mut initialized = false;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        let len = input
            .by_ref()
            .take(FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if len == 0 {
            return Ok(());
        }
        ensure!(len as u64 <= FRAME, "MCP frame too large");
        let reply = match crate::json::parse(&line) {
            Ok(request) => host.reply(request, &mut initialized),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(value) = reply {
            writeln!(output, "{value}")?;
            output.flush()?;
        }
    }
}
