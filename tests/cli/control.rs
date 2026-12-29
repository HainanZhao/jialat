use super::{invoke, run, Workspace};
#[cfg(unix)]
use std::fs;

#[cfg(unix)]
#[test]
fn reservations_survive_interruption_failure_and_competing_runs() {
    use std::process::Command;
    let log = journal();
    let ws = Workspace::new();
    let path = ws.0.join("job.jlt");
    ws.write("job.jlt", "return repo.waitFile(\"pending\")");
    let flags = [
        path.to_str().unwrap(),
        "--journal",
        log.path(),
        "--root",
        ws.path(),
        "--allow",
        "repo.waitFile",
        "--wait-ms",
        "30000",
    ];
    let id = run(&[&["plan"][..], &flags].concat())["planId"]
        .as_str()
        .unwrap()
        .to_owned();
    let execute = [&["run"][..], &flags, &["--approve-plan", &id]].concat();
    let mut child = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .args(&execute)
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if log.0.join(format!(".jialat-receipt-{id}.claim")).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let error = invoke(&execute, "", false);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(error["error"].as_str().unwrap().contains("reserved"));
    assert_eq!(
        run(&["receipt", &id, "--journal", log.path()])["status"],
        "unknown"
    );
    invoke(&["resume", &id, "--journal", log.path()], "", false);
    ws.write("pending", "done");
    invoke(&execute, "", false);

    let flags = [
        "-",
        "--journal",
        log.path(),
        "--allow",
        "none",
        "--max-output-bytes",
        "1",
    ];
    let script = "return 123";
    let plan = invoke(&[&["plan"][..], &flags].concat(), script, true);
    let id = plan["planId"].as_str().unwrap();
    let args = [&["run"][..], &flags, &["--approve-plan", id]].concat();
    assert_eq!(invoke(&args, script, false)["phase"], "output");
    assert_eq!(
        run(&["receipt", id, "--journal", log.path()])["status"],
        "failed"
    );
    invoke(&args, script, false);
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn mcp_server_only_exposes_approved_reads() {
    use super::{json, Command, Stdio, Value, Write};
    use std::io::{BufRead, BufReader};
    let ws = Workspace::new();
    ws.write("sample", "green");
    let mut child = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .args(["mcp", "--root", ws.path(), "--allow", "repo.read"])
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut send = |method: &str, params: Value| {
        writeln!(
            pipe,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        let frame: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(frame["id"], 1);
        frame["result"].clone()
    };
    assert_eq!(
        send("initialize", json!({"protocolVersion":"2025-06-18"}))["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(
        send("tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let mut call = |name: &str, args: Value, ok: bool| {
        let result = send("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(result["isError"], !ok, "{result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    };
    let index = call("jialat_discover", json!({}), true);
    assert!(index.contains("read") && !index.contains("search") && !index.contains("out"));
    call("jialat_discover", json!({"query":"repo.search"}), false);
    call(
        "jialat_plan",
        json!({"source":"return repo.exists(\"sample\")"}),
        false,
    );
    let source = r#"return repo.read("sample").text"#;
    let plan: Value =
        serde_json::from_str(&call("jialat_plan", json!({"source":source}), true)).unwrap();
    let id = &plan["planId"];
    call(
        "jialat_run",
        json!({"source":"return 3","planId":id}),
        false,
    );
    call(
        "jialat_run",
        json!({"source":source,"planId":id,"root":"/"}),
        false,
    );
    assert_eq!(call("jialat_run", json!({"planId":id}), true), "\"green\"");
    call("jialat_run", json!({"planId":id}), false);
    drop(pipe);
    assert!(child.wait().unwrap().success());
}

#[test]
fn discovery_starts_small_and_expands_by_name() {
    assert_eq!(
        run(&["tools", "--index", "--module", "modules/issues.json"])["issues"],
        "get search"
    );
    let full = run(&["tools"]);
    let index = run(&["tools", "--index"]);
    assert!(index.to_string().len() < full.to_string().len() / 2);
    for (group, methods) in full.as_object().unwrap() {
        if group == "types" {
            continue;
        }
        for method in methods.as_object().unwrap().keys() {
            assert!(index[group]
                .as_str()
                .unwrap()
                .split_whitespace()
                .any(|m| m == method));
        }
    }
    assert_eq!(
        run(&["tools", "--index", "repo.search"])
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        run(&["tools", "Hit"])["types"]["Hit"],
        run(&["tools", "repo.search"])["types"]["Hit"]
    );
    assert!(run(&["tools", "LogPage"])["types"]["LogLine"].is_string());
    invoke(&["tools", "--index", "repo.eraze"], "", false);
}

#[cfg(unix)]
#[test]
fn plan_binds_program_bytes_and_distinguishes_possible_from_taken_branches() {
    use std::os::unix::fs::PermissionsExt;
    let ws = Workspace::new();
    let log = journal();
    let program = ws.0.join("test-program");
    ws.write("test-program", "unused executable");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let script = "if false { return tool.run().exitCode }\nreturn 0";
    let flags = [
        "--allow",
        "tool.run",
        "--tool",
        program.to_str().unwrap(),
        "--tool-cwd",
        ws.path(),
        "--journal",
        log.path(),
        "--request-id",
        "job1",
    ];
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), script, true);
    assert_eq!(plan["effects"]["tool.run"], "run");
    let id = plan["planId"].as_str().unwrap();
    let args = [&["run", "-", "--approve-plan", id][..], &flags].concat();
    ws.write("test-program", "changed");
    invoke(&args, script, false);
    ws.write("test-program", "unused executable");
    assert_eq!(invoke(&args, script, true), 0);
    let lookup = ["--request-id", "job1", "--journal", log.path()];
    let receipt = run(&[&["receipt"][..], &lookup].concat());
    assert_eq!(receipt["planId"], id);
    assert_eq!(receipt["next"], "resume");
    assert_eq!(run(&[&["resume"][..], &lookup].concat()), 0);
    invoke(
        &["resume", "--request-id", "unknown", "--journal", log.path()],
        "",
        false,
    );
    assert_eq!(
        run(&["receipt", id, "--journal", log.path()])["calls"]["tool.run"],
        0
    );
    let changed_script = format!("// revised\n{script}");
    let changed = invoke(
        &[&["plan", "-"][..], &flags].concat(),
        &changed_script,
        true,
    );
    invoke(
        &[
            &[
                "run",
                "-",
                "--approve-plan",
                changed["planId"].as_str().unwrap(),
            ][..],
            &flags,
        ]
        .concat(),
        &changed_script,
        false,
    );
}

#[test]
fn isolated_read_has_an_explicit_ceiling_and_no_other_authority() {
    let ws = Workspace::new();
    ws.write("a.txt", "hello");
    let args = [
        "run",
        "-",
        "--isolated",
        "--allow",
        "repo.read",
        "--root",
        ws.path(),
    ];
    let source = r#"return repo.read("a.txt").text"#;
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(invoke(&args, source, true), "hello");
        let err = invoke(
            &[args.as_slice(), &["--max-output-bytes", "6"]].concat(),
            source,
            false,
        );
        assert_eq!(err["phase"], "output");
        assert!(err["error"].as_str().unwrap().contains("6 bytes"));
    } else {
        assert_eq!(invoke(&args, source, false)["phase"], "isolate");
    }
    invoke(&["eval", "1", "--isolated"], "", false);
    for n in ["0", "4097", "-1"] {
        invoke(&["eval", "1", "--max-output-bytes", n], "", false);
    }
    let err = invoke(
        &[
            "run",
            "-",
            "--isolated",
            "--allow",
            "out.create",
            "--write-root",
            ws.path(),
            "--allow-create",
        ],
        "out.create(\"unsafe\",\"x\")\nreturn true",
        false,
    );
    assert_eq!(err["phase"], "authorize");
    assert!(!ws.0.join("unsafe").exists());
}

#[cfg(unix)]
fn journal() -> Workspace {
    use std::os::unix::fs::PermissionsExt;
    let d = Workspace::new();
    fs::set_permissions(&d.0, fs::Permissions::from_mode(0o700)).unwrap();
    d
}

#[test]
#[cfg(unix)]
fn approvals_bind_the_invocation_and_resume_never_runs_again() {
    let ws = Workspace::new();
    let log = journal();
    let script =
        "task create(n:int) needs out: WriteDir { return try out.create(\"once.txt\",\"{n}\") }";
    let flags = [
        "--allow",
        "out.create",
        "--allow-create",
        "--write-root",
        ws.path(),
        "--journal",
        log.path(),
        "--args",
        r#"{"n":7}"#,
    ];
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), script, true);
    assert_eq!(plan["effects"]["out.create"], "change");
    assert!(!ws.0.join("once.txt").exists());
    assert_eq!(fs::read_dir(&log.0).unwrap().count(), 0);
    let id = plan["planId"].as_str().unwrap();
    let exec = |args: &[&str], source: &str, ok| {
        invoke(
            &[&["run", "-", "--approve-plan", id][..], args].concat(),
            source,
            ok,
        )
    };
    let mut changed = flags;
    changed[8] = r#"{"n":8}"#;
    exec(&changed, script, false);
    exec(&flags, &format!("// changed\n{script}"), false);
    exec(
        &[flags.as_slice(), &["--max-calls", "1"]].concat(),
        script,
        false,
    );
    assert!(!ws.0.join("once.txt").exists());
    assert_eq!(exec(&flags, script, true), "once.txt");
    fs::remove_file(ws.0.join("once.txt")).unwrap();
    exec(&flags, script, false);
    let receipt = run(&["receipt", id, "--journal", log.path()]);
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["calls"]["out.create"], 1);
    assert!(!receipt.to_string().contains("once.txt"));
    assert_eq!(run(&["resume", id, "--journal", log.path()]), "once.txt");
    assert!(!ws.0.join("once.txt").exists());
}
