use super::{invoke, run, Workspace};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn python_executable() -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| {
            dir.join(if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            })
        })
        .find(|p| p.is_absolute() && p.is_file())
}

#[test]
fn attempt_requires_a_direct_module_read_and_materialized_arms() {
    let inspect = ["inspect", "-", "--module", "modules/issues.json"];
    for bad in [
        r#"return [12].parallelMap(1, id => match attempt issues.get(id) {
            Ok(issue) => repo.search("hit")
            Err(error) => repo.search("missing")
        })"#,
        r#"return [12].parallelMap(1, id => match attempt repo.read("file") {
            Ok(doc) => doc.text
            Err(error) => error.message
        })"#,
        "return match attempt issues.get(12) { Ok(issue) => 1 Err(error) => 0 }",
    ] {
        assert_eq!(invoke(&inspect, bad, false)["phase"], "check");
    }
}

#[test]
fn attempted_reads_are_exhaustive_and_keep_their_input_positions() {
    let Some(python) = python_executable() else {
        return;
    };
    let ws = Workspace::new();
    let log = ws.0.join("calls");
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/issues_server.py");
    let module = "modules/issues.json";
    let hash = run(&["tools", "--module", module])["module"]["hash"].clone();
    ws.write(
        "binding.json",
        json!({"moduleHash":hash,"protocolVersion":"2026-07-28",
        "program":python,"args":["-I","-B",server,"--record","get_issue",log],
        "tools":{"get":"get_issue"},"effects":{"get":"read"}})
        .to_string(),
    );
    let binding = ws.0.join("binding.json");
    let flags = [
        "run",
        "-",
        "--module",
        module,
        "--mcp",
        binding.to_str().unwrap(),
        "--allow",
        "issues.get",
        "--parallel-allow",
        "issues.get",
        "--args",
        r#"{"ids":[12,999,27]}"#,
    ];
    let script = include_str!("../../examples/lookup.jlt");
    for bad in [
        script.replace("Err(error) => Failed(id, error.code)", ""),
        script.replace("Ok(issue) => Found(id, issue.title)", ""),
        script.replace("issue.title", "issue.id"),
        script.replace("Err(error)", "Ok(error)"),
    ] {
        assert_eq!(invoke(&flags, &bad, false)["phase"], "check");
    }
    assert!(!log.exists());
    for budget in ["--max-calls", "--max-processes", "--max-steps"] {
        let failure = invoke(&[&flags[..], &[budget, "1"]].concat(), script, false);
        assert!(
            failure["error"].as_str().unwrap().contains("budget"),
            "{failure}"
        );
        assert!(!log.exists());
    }
    let ordered = format!(
        "{}return results\n}}",
        script.split_once("let failures =").unwrap().0
    );
    for workers in ["1", "3"] {
        let answer = invoke(
            &[&flags[..], &["--max-workers", workers]].concat(),
            &ordered,
            true,
        );
        assert_eq!(
            answer,
            json!([{"kind":"Found","id":12,"title":"Parser rejects tabs"},
            {"kind":"Failed","id":999,"code":"ModuleError"},
            {"kind":"Found","id":27,"title":"Parser accepts trailing bytes"}])
        );
        assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 3);
        fs::remove_file(&log).unwrap();
    }
    let journal = ws.0.join("journal");
    let journal = journal.to_str().unwrap();
    run(&["journal", "init", journal]);
    let approved = [
        &flags[1..],
        &["--journal", journal, "--request-id", "partial"],
    ]
    .concat();
    let plan = invoke(&[&["plan"][..], &approved].concat(), script, true);
    let args = [
        &["run"][..],
        &approved,
        &["--approve-plan", plan["planId"].as_str().unwrap()],
    ]
    .concat();
    assert_eq!(
        invoke(&args, script, true),
        json!({"succeeded":2,"failures":[{"kind":"Failed","id":999,"code":"ModuleError"}]})
    );
    let receipt = run(&["receipt", "--request-id", "partial", "--journal", journal]);
    assert_eq!(
        receipt["lastParallel"],
        json!(["completed", "toolError", "completed"])
    );
    assert_eq!(receipt["calls"]["issues.get"], 3);
    invoke(&args, script, false);
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 3);
    fs::remove_file(&log).unwrap();
    let ordinary = "task lookup(ids: int[]) { return ids.parallelMap(1, id => issues.get(id)) }";
    let error = invoke(&flags, ordinary, false);
    assert_eq!(
        error["parallel"],
        json!(["completed", "discarded", "cancelled"])
    );
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 2);
}

#[test]
fn handoff_imports_only_selected_schemas_then_calls_three_services() {
    let Some(python) = python_executable() else {
        return;
    };
    let ws = Workspace::new();
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools");
    let issue_server = tools.join("issues_server.py");
    let services = tools.join("release_servers.py");
    let log = ws.0.join("calls");
    let providers = json!([
        {"program":python,"args":["-I","-B",issue_server,"--record","get_issue",log],"tools":{"issue":"get_issue"}},
        {"program":python,"args":["-I","-B",services,"directory","--record",log],"tools":{"owner":"find_owner"}},
        {"program":python,"args":["-I","-B",services,"ci","--record",log],"tools":{"builds":"list_builds"}}
    ]);
    let routes = json!({"name":"Release","version":"1.0.0","protocolVersion":"2026-07-28","providers":providers});
    ws.write("routes.json", routes.to_string());
    let route_path = ws.0.join("routes.json");
    let import = ["mcp", "import", route_path.to_str().unwrap()];
    let contract = run(&import);
    assert_eq!(
        contract,
        serde_json::from_slice::<Value>(&fs::read("modules/release.json").unwrap()).unwrap()
    );
    assert!(!log.exists());
    ws.write("module.json", contract.to_string());
    let module = ws.0.join("module.json");
    let module = module.to_str().unwrap();
    let hash = run(&["tools", "--module", module])["module"]["hash"].clone();
    ws.write(
        "binding.json",
        json!({"moduleHash":hash,"protocolVersion":"2026-07-28","providers":providers,
               "effects":{"owner":"read","builds":"read"}})
        .to_string(),
    );
    let binding = ws.0.join("binding.json");
    let args = [
        "examples/handoff.jlt",
        "--module",
        module,
        "--mcp",
        binding.to_str().unwrap(),
        "--args",
        r#"{"id":12}"#,
        "--parallel-allow",
        "release.owner,release.builds",
        "--allow",
    ];
    invoke(
        &[&args[..], &["release.issue,release.owner"]].concat(),
        "",
        false,
    );
    assert!(!log.exists());
    for workers in ["1", "2"] {
        let result = run(&[
            &args[..],
            &[
                "release.issue,release.owner,release.builds",
                "--max-workers",
                workers,
            ],
        ]
        .concat());
        assert_eq!(result, json!({"failed":[82],"id":12,"team":"compiler"}));
        let calls = fs::read_to_string(&log).unwrap();
        let mut lines = calls.lines().collect::<Vec<_>>();
        if workers == "2" {
            lines[1..].sort_unstable();
        }
        assert_eq!(lines, ["get_issue", "find_owner", "list_builds"]);
        fs::remove_file(&log).unwrap();
    }
    let mut invalid = routes;
    invalid["providers"][0]["tools"]["issue"] = json!("missing_tool");
    ws.write("routes.json", invalid.to_string());
    invoke(&import, "", false);
    assert!(!log.exists());
}

#[test]
fn compose_two_providers_from_a_hundred_method_catalog() {
    let ws = Workspace::new();
    let mut spec: Value =
        serde_json::from_slice(&fs::read("modules/issues.json").unwrap()).unwrap();
    for i in 0..98 {
        spec["methods"][format!("other{i}")] = json!({"inputs":{},"returns":"bool"});
    }
    ws.write("catalog.json", spec.to_string());
    let contract = ws.0.join("catalog.json");
    let module = contract.to_str().unwrap();
    let index = run(&["tools", "--index", "--module", module]);
    assert_eq!(
        index["issues"].as_str().unwrap().split_whitespace().count(),
        100
    );
    let hash = run(&["tools", "issues.search", "--module", module])["module"]["hash"].clone();
    let Some(python) = python_executable() else {
        return;
    };
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/issues_server.py");
    let binding = ws.0.join("binding.json");
    let log = ws.0.join("calls");
    let mut config = json!({"moduleHash":hash,"protocolVersion":"2026-07-28","providers":[
        {"program":python,"args":["-I","-B",server,"--record","get_issue",log],"tools":{"get":"get_issue"}},
        {"program":python,"args":["-I","-B",server,"--record","search_issues",log],"tools":{"search":"search_issues"}}
    ]});
    let args = [
        "examples/related.jlt",
        "--module",
        module,
        "--mcp",
        binding.to_str().unwrap(),
        "--args",
        r#"{"id":12}"#,
        "--allow",
        "issues.get,issues.search",
        "--require-permissions",
    ];
    ws.write("binding.json", config.to_string());
    assert_eq!(run(&args), json!([27]));
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "get_issue\nsearch_issues\n"
    );
    fs::remove_file(&log).unwrap();
    let pipeline = r#"let matches = issues.search("Parser").filter(i => i.open)
        return matches.parallelMap(2, i => issues.get(i.id)).map(i => i.id)"#;
    let flags = [
        "run",
        "-",
        "--module",
        module,
        "--mcp",
        binding.to_str().unwrap(),
        "--allow",
        "issues.get,issues.search",
    ];
    invoke(&flags, pipeline, false);
    assert!(!log.exists());
    let granted = [&flags[..], &["--parallel-allow", "issues.get"]].concat();
    let plan_flags = [&["plan"][..], &granted[1..]].concat();
    for effects in [
        None,
        Some(json!({"get":"unknown"})),
        Some(json!({"get":"change"})),
        Some(json!({"get":"raed"})),
        Some(json!({"get":"read","other0":"read"})),
    ] {
        if let Some(effects) = effects {
            config["effects"] = effects;
        }
        ws.write("binding.json", config.to_string());
        for args in [&granted, &plan_flags] {
            let error = invoke(args, pipeline, false);
            assert_eq!(error["phase"], "authorize", "{error}");
        }
        assert!(!log.exists());
    }
    config["effects"] = json!({"get":"repeatableRead","search":"read"});
    ws.write("binding.json", config.to_string());
    let plan = invoke(&plan_flags, pipeline, true);
    assert_eq!(
        plan["effectContracts"],
        json!({"issues.get":"repeatableRead","issues.search":"read"})
    );
    assert_eq!(plan["effects"]["issues.get"], "contact");
    config["effects"]["get"] = json!("read");
    ws.write("binding.json", config.to_string());
    assert_ne!(
        invoke(&plan_flags, pipeline, true)["planId"],
        plan["planId"]
    );
    assert!(!log.exists());
    assert_eq!(invoke(&granted, pipeline, true), json!([12, 27]));
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "search_issues\nget_issue\nget_issue\n"
    );
    fs::remove_file(&log).unwrap();
    config["providers"][1]["tools"] = json!({});
    ws.write("binding.json", config.to_string());
    invoke(&args, "", false);
    assert!(!log.exists());
}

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
    assert_eq!(alias["effectContracts"], json!({"issues.get":"unknown"}));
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
    let Some(python) = python_executable() else {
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
    let configure = |mode: &str| {
        let _ = fs::remove_file(&marker);
        let mut binding = json!({"moduleHash":hash,"program":python,"protocolVersion":"2026-07-28",
            "args":["-I","-B",server,mode,marker],"tools":{"add":"add_numbers"}});
        if mode != "route" {
            binding["effects"] = json!({"add":"repeatableRead"});
        }
        if mode == "hash" {
            binding["moduleHash"] = json!("changed");
        }
        if mode == "route" {
            binding["tools"] = json!({});
        }
        ws.write("binding.json", binding.to_string());
    };
    let call = |mode: &str, expr: &str, allow: &str, ok: bool| {
        configure(mode);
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
    let pair = r#"let values = parallel { a: math.add(x:1,y:3), b: math.add(x:2,y:3) }
return [values.a.sum,values.b.sum]"#;
    let options = [
        "run",
        "-",
        "--module",
        contract.to_str().unwrap(),
        "--mcp",
        config.to_str().unwrap(),
        "--allow",
        "math.add",
        "--timeout-ms",
        "10000",
    ];
    let granted = [&options[..], &["--parallel-allow", "math.add"]].concat();
    configure("parallel");
    invoke(&options, pair, false);
    invoke(
        &[&granted[..], &["--max-processes", "1"]].concat(),
        pair,
        false,
    );
    assert!(!marker.exists());
    assert_eq!(invoke(&granted, pair, true), json!([4, 5]));
    for n in ["1", "2"] {
        fs::remove_file(marker.with_extension(n)).unwrap();
    }
    configure("parallel-drop");
    let error = invoke(&granted, pair, false);
    assert_eq!(
        error["parallel"],
        json!(["completed", "unknown"]),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(&marker)
            .unwrap()
            .matches("called")
            .count(),
        2
    );
    let collect = r#"let ids = [9,9]
        return ids.parallelMap(1, id => match attempt math.add(x:id,y:3) {
            Ok(answer) => answer.sum
            Err(error) => -1
        })"#;
    configure("error");
    assert_eq!(invoke(&granted, collect, true), json!([-1, -1]));
    for mode in [
        "error-exit",
        "error-trailing",
        "error-sensitive",
        "error-malformed",
        "shape",
        "drop",
    ] {
        configure(mode);
        let failure = invoke(&granted, collect, false);
        let state = if mode == "drop" {
            "unknown"
        } else {
            "discarded"
        };
        assert_eq!(
            failure["parallel"],
            json!([state, "cancelled"]),
            "{mode} {failure}"
        );
        assert!(!failure.to_string().contains("synthetic"));
        assert!(!failure.to_string().contains("private-marker"));
        assert_eq!(fs::read_to_string(&marker).unwrap(), "started called");
    }
    configure("drop");
    let journal = ws.0.join("journal");
    let journal = journal.to_str().unwrap();
    run(&["journal", "init", journal]);
    let approved = [
        &granted[1..],
        &["--journal", journal, "--request-id", "uncertain"],
    ]
    .concat();
    let plan = invoke(&[&["plan"][..], &approved].concat(), collect, true);
    let run_args = [
        &["run"][..],
        &approved,
        &["--approve-plan", plan["planId"].as_str().unwrap()],
    ]
    .concat();
    invoke(&run_args, collect, false);
    let lookup = ["--request-id", "uncertain", "--journal", journal];
    let receipt = run(&[&["receipt"][..], &lookup].concat());
    assert_eq!(receipt["lastParallel"], json!(["unknown", "cancelled"]));
    assert_eq!(receipt["calls"]["math.add"], 1);
    assert_eq!(receipt["next"], "reconcile");
    invoke(&run_args, collect, false);
    invoke(&[&["resume"][..], &lookup].concat(), "", false);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "started called");
    // Give the script enough launches to expose replays. The peer appends
    // one marker per actual tool call, even across process restarts.
    let script = r#"let i = 0
        while i < 5 {
            let r = math.add(x: 9, y: 3) catch e => Answer { sum: 0 }
            i += 1
        }
        return i"#;
    for (mode, completion) in [
        ("drop", "unknown"),
        ("shape", "completed"),
        ("exit", "completed"),
        ("linger", "completed"),
        ("hang", "unknown"),
        ("deadline", "unknown"),
        ("wrong-id", "unknown"),
        ("sensitive", "completed"),
        ("error", "completed"),
    ] {
        configure(mode);
        let failure = invoke(
            &[
                "run",
                "-",
                "--module",
                contract.to_str().unwrap(),
                "--mcp",
                config.to_str().unwrap(),
                "--allow",
                "math.add",
                "--timeout-ms",
                if matches!(mode, "hang" | "linger") {
                    "1500"
                } else {
                    "10000"
                },
                "--deadline-ms",
                if mode == "deadline" { "1500" } else { "15000" },
            ],
            script,
            false,
        );
        assert_eq!(
            fs::read_to_string(&marker).unwrap(),
            "started called",
            "{mode}"
        );
        assert_eq!(failure["dispatched"], true, "{mode}: {failure}");
        assert_eq!(failure["completion"], completion, "{mode}: {failure}");
        if completion == "completed" {
            assert_eq!(failure["resultDiscarded"], true, "{mode}");
        }
        if mode == "deadline" {
            assert_eq!(failure["phase"], "limit");
        }
        assert!(!failure.to_string().contains("private-marker"));
        assert!(!failure.to_string().contains("synthetic"));
    }
    for (mode, calls) in [("ok", "started called"), ("schema", "started")] {
        configure(mode);
        assert_eq!(
            invoke(
                &[
                    "run",
                    "-",
                    "--module",
                    contract.to_str().unwrap(),
                    "--mcp",
                    config.to_str().unwrap(),
                    "--allow",
                    "math.add"
                ],
                script,
                true
            ),
            5
        );
        assert_eq!(fs::read_to_string(&marker).unwrap(), calls.repeat(5));
    }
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
        let failure = call(mode, expr, "math.add", false);
        assert!(failure.get("dispatched").is_none());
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

#[cfg(unix)]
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
