use super::{invoke, run, Workspace};
use serde_json::{json, Value};
use std::{fs, path::Path};

#[test]
fn module_contracts_are_offline_typed_and_collision_checked() {
    let meta = run(&["tools", "issues.search", "--module", "modules/issues.json"]);
    assert_eq!(meta["methods"].as_object().unwrap().len(), 1);
    let report = run(&[
        "inspect",
        "examples/issues.jlt",
        "--module",
        "modules/issues.json",
        "--require-permissions",
    ]);
    assert_eq!(report["module"], meta["module"]);
    assert_eq!(report["throws"], json!(["ModuleError"]));
    assert_eq!(report["returns"], "string[]");
    let src = r#"permissions { issues.get }
      function title(i: Issues, id: int): string throws ModuleError {
        let row = try i.get(id)
        return row.title
      }
      task test() needs repo: Issues {
        let a = [1,2]
        return try title(repo, a.get(0) ?? 1)
      }"#;
    let alias = invoke(
        &[
            "inspect",
            "-",
            "--module",
            "modules/issues.json",
            "--require-permissions",
        ],
        src,
        true,
    );
    assert_eq!(alias["permissions"]["required"], json!(["issues.get"]));
    invoke(
        &["inspect", "-", "--module", "modules/issues.json"],
        "type Issue = { admin: bool }\nreturn 1",
        false,
    );
    let ws = Workspace::new();
    let mut spec: Value =
        serde_json::from_slice(&fs::read("modules/issues.json").unwrap()).unwrap();
    let path = ws.0.join("spec.json");
    let invalid = |v: &Value| {
        ws.write("spec.json", v.to_string());
        invoke(&["tools", "--module", path.to_str().unwrap()], "", false);
    };
    spec["name"] = json!("Git");
    invalid(&spec);
    spec["name"] = json!("Issues");
    spec["types"]["Issue"]["id"] = json!("Issue[]");
    invalid(&spec);
    spec["types"]["Issue"]["id"] = json!("int");
    spec["methods"]["get"]["target"] = json!("hidden");
    invalid(&spec);
    ws.write("spec.json", r#"{"name":"Issues","name":"Other"}"#);
    invoke(&["tools", "--module", path.to_str().unwrap()], "", false);
}

#[test]
fn native_mcp_checks_grants_schemas_and_completion_without_disclosing_provider_logs() {
    let Some(python) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("python3"))
        .find(|p| p.is_absolute() && p.is_file())
    else {
        return;
    };
    let ws = Workspace::new();
    let contract = ws.0.join("math.json");
    let config = ws.0.join("binding.json");
    let marker = ws.0.join("log");
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cli/mcp_server.py");
    ws.write(
        "math.json",
        json!({"name":"Math","version":"1","types":{"Answer":{"sum":"int"}},
        "methods":{"add":{"inputs":{"x":"int","y":"int"},"returns":"Answer"}}})
        .to_string(),
    );
    let hash = run(&["tools", "--module", contract.to_str().unwrap()])["module"]["hash"].clone();
    let call = |mode: &str, expr: &str, allow: &str, ok: bool| {
        let _ = fs::remove_file(&marker);
        let mut binding = json!({"moduleHash":hash,"program":python,"protocolVersion":"2026-07-28",
            "args":["-I","-B",server,mode,marker],"tools":{"add":"add_numbers"}});
        if mode == "hash" {
            binding["moduleHash"] = json!("changed");
        }
        if mode == "route" {
            binding["tools"] = json!({});
        }
        ws.write("binding.json", binding.to_string());
        let result = invoke(
            &[
                "eval",
                expr,
                "--module",
                contract.to_str().unwrap(),
                "--mcp",
                config.to_str().unwrap(),
                "--allow",
                allow,
                "--timeout-ms",
                if mode == "hang" { "1200" } else { "10000" },
                "--max-processes",
                if mode == "limit" { "0" } else { "1" },
            ],
            "",
            ok,
        );
        assert!(!result.to_string().contains("private-marker"));
        assert!(!result.to_string().contains("synthetic"));
        result
    };
    let expr = "math.add(y: 3, x: 9).sum";
    for (mode, source, allow) in [
        ("ok", expr, "none"),
        ("ok", "math.add(9,3)", "math.add"),
        ("ok", "math.add(x: true,y: 3)", "math.add"),
        ("ok", "math.add(x: 9,x: 3)", "math.add"),
        ("ok", "math.add(x: 9,y: 3)", "repo.read,math.add,math.add"),
        ("hash", expr, "math.add"),
        ("route", expr, "math.add"),
        ("limit", expr, "math.add"),
    ] {
        call(mode, source, allow, false);
        assert!(!marker.exists());
    }
    assert_eq!(call("ok", expr, "math.add", true), 12);
    for mode in [
        "schema",
        "cursor",
        "duplicate",
        "rpc",
        "malformed",
        "oversize",
        "unknown",
    ] {
        call(mode, expr, "math.add", false);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "started", "{mode}");
    }
    for mode in [
        "shape",
        "extra",
        "sensitive",
        "error",
        "input",
        "text",
        "wrong-id",
        "drop",
        "hang",
    ] {
        let failure = call(mode, expr, "math.add", false);
        if matches!(mode, "wrong-id" | "drop" | "hang") {
            assert!(failure["error"]
                .as_str()
                .unwrap()
                .contains("completion unknown"));
        }
        if mode == "sensitive" {
            assert_eq!(failure["phase"], "privacy");
        }
        assert_eq!(
            fs::read_to_string(&marker).unwrap(),
            "started called",
            "{mode}"
        );
    }
}

#[test]
fn mixed_capabilities_require_a_review_pin_and_check_data_before_dispatch() {
    let ws = Workspace::new();
    let hash = run(&["tools", "--module", "modules/issues.json"])["module"]["hash"].clone();
    let config = ws.0.join("binding.json");
    let program = super::fixture(&ws, "echo started > \"$0.started\"");
    ws.write(
        "binding.json",
        json!({
            "protocolVersion":"2026-07-28","moduleHash":hash,"program":program,
            "args":[],"tools":{"search":"search_issues"}
        })
        .to_string(),
    );
    let args = [
        "run",
        "-",
        "--module",
        "modules/issues.json",
        "--mcp",
        config.to_str().unwrap(),
        "--allow",
        "repo.read,issues.search",
        "--root",
        ws.path(),
    ];
    let src = r#"permissions { repo.read, issues.search }
let data = repo.read("question.txt")
return issues.search(data.text)"#;
    assert_eq!(invoke(&args, src, false)["phase"], "authorize");
    let info = invoke(
        &["inspect", "-", "--module", "modules/issues.json"],
        src,
        true,
    );
    let mut pinned = args.to_vec();
    pinned.extend(["--reviewed", info["sourceHash"].as_str().unwrap()]);
    ws.write("question.txt", "password=synthetic");
    assert_eq!(invoke(&pinned, src, false)["phase"], "privacy");
    let combined = r#"return issues.search("pass" + "word=synthetic")"#;
    assert_eq!(invoke(&args, combined, false)["phase"], "privacy");
    let denied = r#"return issues.get(12)"#;
    assert_eq!(invoke(&args, denied, false)["phase"], "authorize");
    assert!(!ws.0.join("client.started").exists());
}
