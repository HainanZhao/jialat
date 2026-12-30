//! Stdio host for isolated scripts. Every script runs in a fresh CLI child.
//! The client supplies source and typed inputs. Only the host constructs argv.
use crate::control::publication::Publication;
use crate::{catalog, mcp, privacy, process};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};

const FRAME: u64 = 65536;
const LEGACY: &str = "2025-11-25";
const VERSIONS: [&str; 5] = [
    mcp::VERSION,
    LEGACY,
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

// Private pipe framing. User source and arguments never appear in argv or
// scratch files. The workspace identity is supplied only by the parent.
pub fn input() -> Result<(String, String, String)> {
    let mut bytes = Vec::new();
    io::stdin().take(2 * FRAME + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= 2 * FRAME, "MCP input too large");
    let mut data = crate::json::parse(&bytes)?;
    let Some(Value::String(source)) = data.get_mut("source").map(Value::take) else {
        anyhow::bail!("missing source")
    };
    ensure!(data["args"].is_object(), "expected argument object");
    Ok((source, data["args"].to_string(), data["root"].to_string()))
}

fn policy(args: &[String]) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    let mut iter = args.iter();
    while let Some(key) = iter.next() {
        ensure!(seen.insert(key), "duplicate MCP host option");
        let (low, high) = match key.as_str() {
            "--strict-privacy" | "--require-permissions" => continue,
            "--max-calls" => (0, 10_000),
            "--max-steps" => (1, 1_000_000),
            "--deadline-ms" => (1, 30_000),
            "--max-memory-mib" => (1, 256),
            "--max-output-bytes" => (1, 4096),
            _ => anyhow::bail!("unsupported MCP host option"),
        };
        let value = iter.next().context("missing MCP limit")?.parse::<u64>()?;
        ensure!(
            (low..=high).contains(&value),
            "MCP {key} must be {low} to {high}"
        );
    }
    Ok(())
}

fn tools(publish: bool) -> Value {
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
            "Check source and optional task arguments. Review effects, targets and limits.",
            vec!["source", "args"],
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
            props[key] = json!({"type":if key=="args" {"object"} else {"string"}});
        }
        list.push(json!({"name":name,"description":description,"inputSchema":{
            "type":"object","properties":props,"required":required,"additionalProperties":false}}));
    }
    if publish {
        list.push(json!({"name":"jialat_publish",
            "description":"Evaluate a plan and publish its complete JSON answer to the one host-approved file.",
            "inputSchema":{"type":"object","properties":{"planId":{"type":"string"}},
                "required":["planId"],"additionalProperties":false}}));
        list.push(json!({"name":"jialat_receipt",
            "description":"Read the receipt for this host-approved publication. No script runs.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
    }
    json!({"tools":list})
}

struct Host<'a> {
    root: &'a str,
    workspace: cap_std::fs::Dir,
    allow: &'a str,
    policy: &'a [String],
    index: Value,
    pending: VecDeque<(String, Vec<u8>)>,
    publication: Option<Publication>,
}

impl Host<'_> {
    fn call(&mut self, params: &Value) -> Result<(bool, String)> {
        let name = params["name"].as_str().context("missing tool")?;
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        let fields = args.as_object().context("expected arguments")?;
        if name == "jialat_receipt" {
            ensure!(fields.is_empty(), "receipt takes no arguments");
            let publication = self
                .publication
                .as_ref()
                .context("publication unavailable")?;
            return match publication.receipt() {
                Ok(receipt) => Ok((false, receipt.to_string())),
                Err(_) => Ok((true, "No readable publication receipt".into())),
            };
        }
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
        let publish = name == "jialat_publish";
        ensure!(plan || publish || name == "jialat_run", "unknown tool");
        if publish {
            let publication = self
                .publication
                .as_ref()
                .context("publication unavailable")?;
            if let Err(error) = publication.available() {
                privacy::text(&error.to_string())?;
                return Ok((true, error.to_string()));
            }
        }
        let exe = std::env::current_exe()?;
        let mut cmd = process::command(exe.to_str().context("expected UTF-8 path")?);
        #[cfg(windows)]
        cmd.env("LOCALAPPDATA", crate::isolate::windows::local_app_data()?);
        cmd.args([
            if plan { "plan" } else { "run" },
            "-",
            "--isolated",
            "--mcp-request",
            "--root",
            self.root,
            "--allow",
            self.allow,
        ]);
        if self.publication.is_some() {
            // A publication profile checks the same exact mode during plan
            // and execution. Agent choices cannot turn a preview into a file.
            cmd.arg("--exact");
        }
        cmd.args(self.policy);
        let input = if plan {
            ensure!(
                fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "source" | "args")),
                "unexpected plan arguments"
            );
            let source = args["source"].as_str().context("expected source")?;
            let values = args.get("args").unwrap_or(&empty);
            ensure!(values.is_object(), "expected argument object");
            #[cfg(not(windows))]
            let root = crate::retained::identity(
                &self.workspace.try_clone()?.into_std_file().metadata()?,
                false,
            )?;
            #[cfg(windows)]
            let root = crate::control::windows::directory_id(
                std::path::Path::new(self.root),
                Some(&self.workspace),
            )?;
            serde_json::to_vec(&json!({"source":source,"args":values,"root":root}))?
        } else {
            ensure!(fields.len() == 1, "unexpected run arguments");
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
        let output = process::capture_input(cmd, Some(input.clone()), 35000, 8192)?;
        ensure!(!output.timeout && output.complete, "incomplete response");
        let failed = output.code != 0;
        // sandbox_init can write native diagnostics directly to stderr
        // before the runner's JSON. Return only the known, fixed error.
        #[cfg(target_os = "macos")]
        if !plan && output.code == 1 && output.stdout.is_empty() {
            let diagnostic = json!({"phase":"isolate","error":"macOS isolation unavailable"});
            if output
                .stderr
                .ends_with(format!("{diagnostic}\n").as_bytes())
            {
                return Ok((true, diagnostic.to_string()));
            }
        }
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
            self.pending.push_back((id, input));
            // CLI hosts see all fingerprints. The agent needs one handle.
            data.as_object_mut()
                .unwrap()
                .retain(|key, _| !key.ends_with("Hash"));
            if let Some(publication) = &self.publication {
                data["publication"] = publication.target();
            }
        }
        if publish && !failed {
            let id = args["planId"].as_str().context("missing planId")?;
            let publication = self
                .publication
                .as_ref()
                .context("publication unavailable")?;
            return match publication.publish(id, &data) {
                Ok(answer) => Ok((false, answer.to_string())),
                Err(_) => Ok((
                    true,
                    "Publication unconfirmed. Check jialat_receipt.".into(),
                )),
            };
        }
        Ok((failed, data.to_string()))
    }

    fn reply(&mut self, request: Value, initialized: &mut bool) -> Option<Value> {
        let id = request.get("id")?;
        let error =
            |code, msg: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}});
        if !(id.is_i64()
            || id.is_u64()
            || id
                .as_str()
                .is_some_and(|s| s.len() <= 256 && privacy::text(s).is_ok()))
            || request["jsonrpc"] != "2.0"
        {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
            );
        }
        let params = &request["params"];
        let method = request["method"].as_str();
        let meta = &params["_meta"];
        let version = meta.get("io.modelcontextprotocol/protocolVersion");
        let modern = version.is_some() || !*initialized && method != Some("initialize");
        if modern {
            let Some(v) = version.and_then(Value::as_str) else {
                return Some(error(-32602, "Missing protocol version"));
            };
            if v != mcp::VERSION {
                let mut reply = error(-32022, "Unsupported protocol version");
                reply["error"]["data"] = json!({"supported":VERSIONS});
                if v.len() == 10 && v.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                    reply["error"]["data"]["requested"] = json!(v);
                }
                return Some(reply);
            }
            if !meta["io.modelcontextprotocol/clientCapabilities"].is_object() {
                return Some(error(-32602, "Missing client capabilities"));
            }
        }
        let info = json!({"name":"jialat","version":env!("CARGO_PKG_VERSION")});
        let mut result = match method {
            Some("server/discover") if modern => {
                json!({"supportedVersions":VERSIONS,"capabilities":{"tools":{}},
                "_meta":{"io.modelcontextprotocol/serverInfo":info}})
            }
            Some("initialize") if !modern && !*initialized => {
                *initialized = true;
                let version = match params["protocolVersion"].as_str() {
                    Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18")) => v,
                    _ => LEGACY,
                };
                json!({"protocolVersion":version,"capabilities":{"tools":{}},
                       "serverInfo":info})
            }
            Some("ping") => json!({}),
            Some("tools/list") => tools(self.publication.is_some()),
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
        if modern {
            result["resultType"] = json!("complete");
            if matches!(method, Some("server/discover" | "tools/list")) {
                result["ttlMs"] = json!(0);
                result["cacheScope"] = json!("private");
            }
        }
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub fn serve(args: &[String]) -> Result<()> {
    let [a, root, b, allow, options @ ..] = args else {
        anyhow::bail!("expected --root DIR --allow LIST")
    };
    ensure!(
        a == "--root" && b == "--allow" && !root.starts_with("--"),
        "expected --root DIR --allow LIST"
    );
    let (publication, options) = match options {
        [flag, file, write, output, store, journal, request, id, rest @ ..]
            if flag == "--publish"
                && write == "--write-root"
                && store == "--journal"
                && request == "--request-id" =>
        {
            (Some((file, output, journal, id)), rest)
        }
        _ => (None, options),
    };
    policy(options)?;
    ensure!(
        cfg!(any(target_os = "linux", target_os = "macos", windows)),
        "MCP hosting requires OS isolation on macOS, Linux or Windows"
    );
    privacy::path(root)?;
    let canonical = std::fs::canonicalize(root)?;
    let root = canonical.to_str().context("expected UTF-8 workspace")?;
    privacy::path(root)?;
    ensure!(canonical.is_dir(), "expected workspace");
    #[cfg(not(windows))]
    let workspace = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    #[cfg(windows)]
    let workspace =
        cap_std::fs::Dir::from_std_file(crate::control::windows::open_directory(&canonical)?);
    if allow != "none" {
        ensure!(
            allow.split(',').all(catalog::isolated_read),
            "MCP requires explicit repo methods"
        );
    }
    let publication = publication
        .map(|(file, output, journal, id)| Publication::open(root, file, output, journal, id))
        .transpose()?;
    let mut host = Host {
        root,
        workspace,
        allow,
        policy: options,
        index: catalog::granted(allow)?,
        pending: VecDeque::new(),
        publication,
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
