use super::{invoke, json, Command, Stdio, Value, Workspace, Write};

#[test]
fn malformed_internal_input_fails_without_panicking_or_echoing_bytes() {
    let ws = Workspace::new();
    let args = [
        "plan",
        "-",
        "--mcp-request",
        "--isolated",
        "--allow",
        "none",
        "--root",
        ws.path(),
    ];
    for bad in [
        "42",
        "[]",
        "null",
        r#"{"source":1,"args":{},"root":[]}"#,
        r#"{"source":"return 1","args":false}"#,
    ] {
        let err = invoke(&args, bad, false);
        assert_eq!(err["phase"], "source");
    }
}
use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Child, ChildStdout},
};

struct Client(Child, BufReader<ChildStdout>);

impl Client {
    fn new(root: &Workspace, flags: &[&str]) -> Self {
        Self::launch(Command::new(env!("CARGO_BIN_EXE_jialat")), root, flags)
    }
    fn launch(mut command: Command, root: &Workspace, flags: &[&str]) -> Self {
        let mut child = command
            .args(["mcp", "--root", root.path(), "--allow", "repo.read"])
            .args(flags)
            .env("PATH", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Self(child, reader)
    }
    fn send(&mut self, method: &str, params: Value) {
        writeln!(
            self.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":3,"method":method,"params":params})
        )
        .unwrap();
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.send(method, params);
        let mut line = String::new();
        assert!(self.1.read_line(&mut line).unwrap() > 0);
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], 3);
        response
    }
    fn modern(&mut self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}});
        let reply = self.rpc(method, params);
        assert_eq!(reply["result"]["resultType"], "complete", "{reply}");
        reply["result"].clone()
    }
    fn call(&mut self, name: &str, args: Value, success: bool) -> String {
        let result = self.modern("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(result["isError"], !success, "{result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.0.stdin.take();
        let _ = self.0.wait();
    }
}

#[test]
fn host_approved_publication_recovers_by_request_after_disconnect() {
    let root = Workspace::new();
    let out = Workspace::new();
    let journal = Workspace::new();
    fs::remove_dir(&journal.0).unwrap();
    invoke(&["journal", "init", journal.path()], "", true);
    root.write("source.txt", "approved report");
    let flags = [
        "--publish",
        "report.json",
        "--write-root",
        out.path(),
        "--journal",
        journal.path(),
        "--request-id",
        "report-1",
    ];
    let mut client = Client::new(&root, &flags);
    let tools = client.modern("tools/list", json!({}));
    assert!(tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "jialat_publish"));
    let source = r#"return {text: repo.read("source.txt").text}"#;
    let plan: Value =
        serde_json::from_str(&client.call("jialat_plan", json!({"source":source}), true)).unwrap();
    assert_eq!(plan["publication"]["path"], "report.json");
    assert!(!out.0.join("report.json").exists());
    client.call(
        "jialat_publish",
        json!({"planId":plan["planId"],"path":"other.json"}),
        false,
    );
    assert!(!out.0.join("report.json").exists());
    out.write("report.json", "previous");
    client.call("jialat_publish", json!({"planId":plan["planId"]}), false);
    assert_eq!(fs::read(out.0.join("report.json")).unwrap(), b"previous");
    fs::remove_file(out.0.join("report.json")).unwrap();
    client.send(
        "tools/call",
        json!({"name":"jialat_publish","arguments":{"planId":plan["planId"]},"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}}}),
    );
    // Close input and let the host finish without reading the reply.
    drop(client);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(out.0.join("report.json")).unwrap()).unwrap(),
        json!({"text":"approved report"})
    );
    fs::remove_file(out.0.join("report.json")).unwrap();
    let mut resumed = Client::new(&root, &flags);
    let receipt: Value =
        serde_json::from_str(&resumed.call("jialat_receipt", json!({}), true)).unwrap();
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["calls"]["out.writeJson"], 1);
    let answer = invoke(
        &[
            "resume",
            "--request-id",
            "report-1",
            "--journal",
            journal.path(),
        ],
        "",
        true,
    );
    assert_eq!(answer["path"], "report.json");
    assert_eq!(answer["requestId"], "report-1");
    let plan: Value =
        serde_json::from_str(&resumed.call("jialat_plan", json!({"source":source}), true)).unwrap();
    resumed.call("jialat_publish", json!({"planId":plan["planId"]}), false);
    assert!(!out.0.join("report.json").exists());
    assert!(!out.0.join("other.json").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn nested_sandbox_fails_closed_with_a_structured_error() {
    let root = Workspace::new();
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args([
        "-p",
        "(version 1)(allow default)(deny network*)",
        env!("CARGO_BIN_EXE_jialat"),
    ]);
    let mut client = Client::launch(cmd, &root, &[]);
    let plan: Value =
        serde_json::from_str(&client.call("jialat_plan", json!({"source":"return 42"}), true))
            .unwrap();
    let key = json!({"planId":plan["planId"]});
    let failed = client.call("jialat_run", key.clone(), false);
    assert_eq!(
        serde_json::from_str::<Value>(&failed).unwrap_or_else(|_| panic!("{failed}")),
        json!({"phase":"isolate","error":"macOS isolation unavailable"})
    );
    assert!(client.call("jialat_run", key, false).contains("consumed"));
}

#[test]
fn per_request_discovery_never_turns_into_ambient_authority() {
    let root = Workspace::new();
    let mut client = Client::new(&root, &[]);
    let discovery = client.modern("server/discover", json!({}));
    assert!(discovery["ttlMs"].is_u64());
    assert_eq!(discovery["cacheScope"], "private");
    assert!(discovery["capabilities"]["tools"].is_object());
    assert!(discovery["supportedVersions"]
        .as_array()
        .unwrap()
        .contains(&json!("2026-07-28")));
    assert_eq!(client.rpc("tools/list", json!({}))["error"]["code"], -32602);
    let meta = json!({"io.modelcontextprotocol/protocolVersion":"2099-01-01","io.modelcontextprotocol/clientCapabilities":{}});
    assert_eq!(
        client.rpc("tools/list", json!({"_meta":meta}))["error"]["code"],
        -32022
    );
    let list = client.modern("tools/list", json!({}));
    assert!(list["ttlMs"].is_u64());
    assert_eq!(list["cacheScope"], "private");
    assert_eq!(
        list["tools"][1]["inputSchema"]["properties"]["args"]["type"],
        "object"
    );
    let index: Value =
        serde_json::from_str(&client.call("jialat_discover", json!({}), true)).unwrap();
    assert_eq!(
        index,
        super::run(&["tools", "--index", "--allow", "repo.read"])
    );
    assert_eq!(index["repo"], "json read");
    assert!(index.get("tool").is_none());
}

#[test]
fn host_limits_and_input_types_survive_the_plan_run_boundary() {
    let root = Workspace::new();
    root.write("a", "ok");
    root.write("b", "too long");
    let mut client = Client::new(
        &root,
        &[
            "--strict-privacy",
            "--require-permissions",
            "--max-output-bytes",
            "4",
            "--max-calls",
            "1",
        ],
    );
    let src="permissions { repo.read }\ntask load(file:string) needs repo:ReadDir { return try repo.read(file).text }";
    for bad in [
        json!({"source":src,"args":{"file":1}}),
        json!({"source":src,"args":[]}),
        json!({"source":"return 1"}),
        json!({"source":src,"allow":"out.create"}),
    ] {
        client.call("jialat_plan", bad, false);
    }
    let mut plan = |file: &str| -> Value {
        serde_json::from_str(&client.call(
            "jialat_plan",
            json!({"source":src,"args":{"file":file}}),
            true,
        ))
        .unwrap()
    };
    let a = plan("a");
    let b = plan("b");
    assert_eq!(a["limits"]["calls"], 1);
    assert_eq!(a["strictPrivacy"], true);
    assert_ne!(a["planId"], b["planId"]);
    assert_eq!(
        client.call("jialat_run", json!({"planId":a["planId"]}), true),
        "\"ok\""
    );
    let err = client.call("jialat_run", json!({"planId":b["planId"]}), false);
    assert!(err.contains("4 bytes") && !err.contains("too long"));
    client.call("jialat_run", json!({"planId":b["planId"]}), false);
}

#[test]
fn replacing_the_registered_root_cannot_retarget_a_new_plan() {
    let parent = Workspace::new();
    let root = Workspace::new();
    let mut client = Client::new(&root, &[]);
    client.modern("server/discover", json!({}));
    let moved = fs::rename(&root.0, parent.0.join("original"));
    #[cfg(windows)]
    {
        // The server holds a handle without delete sharing on Windows.
        assert!(matches!(moved.unwrap_err().raw_os_error(), Some(5 | 32)));
        drop(client);
        fs::rename(&root.0, parent.0.join("original")).unwrap();
    }
    #[cfg(not(windows))]
    {
        moved.unwrap();
        root.write("sample", "other root");
        client.call(
            "jialat_plan",
            json!({"source":"return repo.read(\"sample\").text"}),
            false,
        );
    }
}

#[test]
fn server_rejects_policy_expansion_at_startup() {
    let root = Workspace::new();
    let args = ["mcp", "--root", root.path(), "--allow", "repo.read"];
    for extra in [
        ["--max-calls", "10001"],
        ["--deadline-ms", "30001"],
        ["--max-processes", "1"],
        ["--write-root", root.path()],
    ] {
        invoke(&[&args[..], &extra].concat(), "", false);
    }
}
