use super::{invoke, run, Workspace};
#[cfg(any(unix, windows))]
use std::fs;

#[test]
fn ensure_checks_helpers_and_unreachable_conditions_before_execution() {
    let bad = invoke(&["run", "-"], "if false { ensure 1 }\nreturn true", false);
    assert_eq!(bad["code"], "TYPE_MISMATCH");
    assert_eq!(bad["expected"], "bool");
    let script = r#"function checked(ok: bool): int throws IOError {
  ensure ok
  return 7
}
return checked(false) catch error => 0"#;
    let report = invoke(&["inspect", "-"], script, true);
    assert_eq!(report["ensureLines"], serde_json::json!([2]));
    let failure = invoke(&["run", "-"], script, false);
    assert_eq!(failure["code"], "ENSURE_FAILED");
    assert_eq!(failure["line"], 2);
    assert_eq!(
        invoke(
            &["run", "-"],
            &script.replace("checked(false)", "checked(true)"),
            true
        ),
        7
    );
}

#[cfg(any(unix, windows))]
#[test]
fn ensure_counts_loop_evaluations_and_preserves_condition_errors() {
    let log = journal();
    let script = "for n in [1,2,3] { ensure n > 0 }\nreturn 7";
    let flags = [
        "-",
        "--allow",
        "none",
        "--journal",
        log.path(),
        "--request-id",
        "loop",
    ];
    let plan = invoke(&[&["plan"][..], &flags].concat(), script, true);
    let id = plan["planId"].as_str().unwrap();
    assert_eq!(
        invoke(
            &[&["run"][..], &flags, &["--approve-plan", id]].concat(),
            script,
            true
        ),
        7
    );
    let receipt = run(&["receipt", "--request-id", "loop", "--journal", log.path()]);
    assert_eq!(receipt["checks"], serde_json::json!({"passed":3}));
    let error = invoke(
        &["run", "-"],
        "let xs = [1]\nensure xs[2] == 1\nreturn 7",
        false,
    );
    assert_eq!(error["phase"], "execute");
    assert_ne!(error["code"], "ENSURE_FAILED");
}

#[cfg(any(unix, windows))]
#[test]
fn ensure_records_only_evaluated_checks_and_stops_later_writes() {
    let log = journal();
    let out = Workspace::new();
    let script = r#"ensure true
if false { ensure false }
out.create("before", "done")
ensure "private marker" == ""
out.create("after", "unreachable")
return true"#;
    let flags = [
        "-",
        "--allow",
        "out.create",
        "--allow-create",
        "--write-root",
        out.path(),
        "--journal",
        log.path(),
        "--request-id",
        "verified",
    ];
    let plan = invoke(&[&["plan"][..], &flags].concat(), script, true);
    assert_eq!(plan["ensureLines"], serde_json::json!([1, 2, 4]));
    let id = plan["planId"].as_str().unwrap();
    let error = invoke(
        &[&["run"][..], &flags, &["--approve-plan", id]].concat(),
        script,
        false,
    );
    assert_eq!(error["code"], "ENSURE_FAILED");
    assert!(!error.to_string().contains("private marker"));
    assert!(out.0.join("before").exists());
    assert!(!out.0.join("after").exists());
    let receipt = run(&[
        "receipt",
        "--request-id",
        "verified",
        "--journal",
        log.path(),
    ]);
    assert_eq!(receipt["status"], "failed");
    assert_eq!(receipt["next"], "reconcile");
    assert_eq!(
        receipt["checks"],
        serde_json::json!({"passed":1,"failedLine":4})
    );
    assert!(!receipt.to_string().contains("private marker"));
}

#[cfg(any(unix, windows))]
#[test]
fn receipts_distinguish_completed_failed_and_cancelled_reads() {
    let log = journal();
    let ws = Workspace::new();
    ws.write("first", "a");
    let script =
        r#"return parallel { a:repo.read("first"), b:repo.read("missing"), c:repo.read("last") }"#;
    let flags = [
        "-",
        "--allow",
        "repo.read",
        "--root",
        ws.path(),
        "--journal",
        log.path(),
        "--max-workers",
        "1",
        "--request-id",
        "reads",
    ];
    let plan = invoke(&[&["plan"][..], &flags].concat(), script, true);
    assert_eq!(plan["limits"]["workers"], 1);
    let id = plan["planId"].as_str().unwrap();
    invoke(
        &[&["run"][..], &flags, &["--approve-plan", id]].concat(),
        script,
        false,
    );
    let receipt = run(&["receipt", "--request-id", "reads", "--journal", log.path()]);
    assert_eq!(receipt["status"], "failed");
    assert_eq!(receipt["calls"]["repo.read"], 2);
    assert_eq!(
        receipt["lastParallel"],
        serde_json::json!(["completed", "failed", "cancelled"])
    );
}

#[cfg(any(unix, windows))]
#[test]
fn output_budget_does_not_turn_completed_effects_into_failed_execution() {
    let log = journal();
    let out = Workspace::new();
    let script = r#"out.create("report.txt", "done")
        return 12345"#;
    let flags = [
        "-",
        "--allow",
        "out.create",
        "--allow-create",
        "--write-root",
        out.path(),
        "--journal",
        log.path(),
        "--request-id",
        "short-answer",
        "--max-output-bytes",
        "1",
    ];
    let plan = invoke(&[&["plan"][..], &flags].concat(), script, true);
    let id = plan["planId"].as_str().unwrap();
    let exec = [&["run"][..], &flags, &["--approve-plan", id]].concat();
    assert_eq!(invoke(&exec, script, false)["phase"], "output");
    assert_eq!(fs::read(out.0.join("report.txt")).unwrap(), b"done");
    let receipt = run(&[
        "receipt",
        "--request-id",
        "short-answer",
        "--journal",
        log.path(),
    ]);
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["next"], "done");
    assert_eq!(receipt["answerState"], "outputLimit");
    assert_eq!(receipt["calls"]["out.create"], 1);
    fs::remove_file(out.0.join("report.txt")).unwrap();
    invoke(&exec, script, false);
    assert!(!out.0.join("report.txt").exists());
}

#[cfg(any(unix, windows))]
#[test]
fn journal_deadline_covers_cache_contention_after_a_write() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    for ttl in ["60", "0"] {
        let log = journal();
        let ws = Workspace::new();
        ws.write("job.jlt", r#"return out.create("once", "sent")"#);
        let source = ws.0.join("job.jlt");
        let flags = [
            source.to_str().unwrap(),
            "--write-root",
            ws.path(),
            "--allow-create",
            "--allow",
            "out.create",
            "--journal",
            log.path(),
            "--deadline-ms",
            "1500",
            "--retain-seconds",
            ttl,
        ];
        let plan = run(&[&["plan"][..], &flags].concat());
        let id = plan["planId"].as_str().unwrap();
        let execute = [&["run"][..], &flags, &["--approve-plan", id]].concat();
        run(&["prune", "--journal", log.path()]);
        #[cfg(unix)]
        let lock = fs::File::open(&log.0).unwrap();
        #[cfg(windows)]
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(log.0.join(".jialat-receipt-cache.lock"))
            .unwrap();
        fs2::FileExt::lock_exclusive(&lock).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args(&execute)
            .env("PATH", "")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        if child.try_wait().unwrap().is_none() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("runner waited for the cache lock past its deadline");
        }
        let result = child.wait_with_output().unwrap();
        drop(lock);
        assert_eq!(fs::read(ws.0.join("once")).unwrap(), b"sent");
        let receipt = run(&["receipt", id, "--journal", log.path()]);
        if ttl == "0" {
            assert!(result.status.success() && result.stderr.is_empty());
            assert_eq!(receipt["status"], "completed");
            assert_eq!(receipt["answerState"], "disabled");
        } else {
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            let error: super::Value = serde_json::from_slice(&result.stderr).unwrap();
            assert_eq!(error["phase"], "limit");
            assert_eq!(error["error"], "run deadline exceeded");
            assert_eq!(receipt["status"], "unknown");
            assert_eq!(receipt["next"], "reconcile");
        }
        fs::remove_file(ws.0.join("once")).unwrap();
        invoke(&execute, "", false);
        assert!(!ws.0.join("once").exists());
    }
}

#[cfg(unix)]
#[test]
fn cache_failure_cannot_hide_completion_or_enable_another_attempt() {
    let log = journal();
    let flags = ["--journal", log.path(), "--allow", "none"];
    let src = "return 24";
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), src, true);
    let id = plan["planId"].as_str().unwrap();
    let exec = [&["run", "-", "--approve-plan", id][..], &flags].concat();
    invoke(&exec, src, true);
    let lookup = ["receipt", id, "--journal", log.path()];
    let expiry = run(&lookup)["answerExpiresAt"].as_u64().unwrap();
    let file = log
        .0
        .join(format!(".jialat-receipt-{id}.{expiry:016x}.answer"));
    fs::write(&file, "broken").unwrap();
    let receipt = run(&lookup);
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["answerState"], "invalid");
    assert_eq!(receipt["resumable"], false);
    invoke(&["resume", id, "--journal", log.path()], "", false);
    invoke(&exec, src, false);
    fs::remove_file(file).unwrap();
    assert_eq!(run(&lookup)["answerState"], "missing");
}

#[cfg(unix)]
#[test]
fn journal_sweeps_expired_answers_before_accounting_for_quota() {
    use std::os::unix::fs::PermissionsExt;
    let log = journal();
    let old = "a".repeat(64);
    let old_file = log
        .0
        .join(format!(".jialat-receipt-{old}.0000000000000001.answer"));
    fs::write(
        &old_file,
        super::json!({"planId":old,"answer":1,"expiresAt":1}).to_string(),
    )
    .unwrap();
    fs::set_permissions(&old_file, fs::Permissions::from_mode(0o600)).unwrap();
    let fill = log
        .0
        .join(format!(".jialat-receipt-{old}.ffffffffffffffff.answer"));
    fs::File::create(&fill).unwrap().set_len(64 << 20).unwrap();
    let flags = ["--journal", log.path(), "--allow", "none"];
    let src = "return 123";
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), src, true);
    assert!(old_file.exists());
    let id = plan["planId"].as_str().unwrap();
    let exec = [&["run", "-", "--approve-plan", id][..], &flags].concat();
    assert_eq!(invoke(&exec, src, true), 123);
    assert!(!old_file.exists());
    let receipt = run(&["receipt", id, "--journal", log.path()]);
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["answerState"], "quota");
    assert_eq!(receipt["resumable"], false);
    fs::remove_file(fill).unwrap();
    invoke(&exec, src, false);
    std::os::unix::fs::symlink(log.0.join(format!(".jialat-receipt-{id}.done")), old_file).unwrap();
    invoke(&["prune", "--journal", log.path()], "", false);
    assert_eq!(run(&["receipt", id, "--journal", log.path()]), receipt);
}

#[cfg(unix)]
#[test]
fn expiry_removes_only_answers_and_keeps_the_request_reserved() {
    let log = journal();
    let flags = [
        "--journal",
        log.path(),
        "--request-id",
        "build42",
        "--allow",
        "none",
    ];
    let src = "return \"only-in-answer\"";
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), src, true);
    assert_eq!(plan["retainSeconds"], 28800);
    let limited = [flags.as_slice(), &["--retain-seconds", "1"]].concat();
    let short = invoke(&[&["plan", "-"][..], &limited].concat(), src, true);
    let id = short["planId"].as_str().unwrap();
    assert_ne!(id, plan["planId"]);
    let exec = [&["run", "-", "--approve-plan", id][..], &limited].concat();
    assert_eq!(invoke(&exec, src, true), "only-in-answer");
    let done = log.0.join(format!(".jialat-receipt-{id}.done"));
    let before = fs::read_to_string(&done).unwrap();
    assert!(!before.contains("only-in-answer"));
    log.write("unrelated.answer", "keep");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let prune = ["prune", "--journal", log.path()];
    assert_eq!(run(&prune)["removed"], 1);
    assert_eq!(run(&prune)["removed"], 0);
    assert_eq!(fs::read_to_string(done).unwrap(), before);
    assert!(log.0.join("unrelated.answer").exists());
    let receipt = run(&[
        "receipt",
        "--request-id",
        "build42",
        "--journal",
        log.path(),
    ]);
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["next"], "done");
    assert_eq!(receipt["answerState"], "expired");
    assert_eq!(receipt["resumable"], false);
    invoke(&["resume", id, "--journal", log.path()], "", false);
    invoke(&exec, src, false);
}

#[cfg(any(unix, windows))]
#[test]
fn metadata_only_journal_never_persists_answer_or_digest() {
    let log = journal();
    let flags = [
        "--journal",
        log.path(),
        "--allow",
        "none",
        "--retain-seconds",
        "0",
    ];
    let src = "return \"private-output\"";
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), src, true);
    let id = plan["planId"].as_str().unwrap();
    assert_eq!(
        invoke(
            &[&["run", "-", "--approve-plan", id][..], &flags].concat(),
            src,
            true
        ),
        "private-output"
    );
    let receipt = run(&["receipt", id, "--journal", log.path()]);
    assert_eq!(receipt["answerState"], "disabled");
    assert_eq!(receipt["resumable"], false);
    assert!(receipt["answerHash"].is_null());
    for file in fs::read_dir(&log.0).unwrap() {
        assert!(!fs::read_to_string(file.unwrap().path())
            .unwrap()
            .contains("private-output"));
    }
    invoke(
        &[
            "plan",
            "-",
            "--journal",
            log.path(),
            "--allow",
            "none",
            "--retain-seconds",
            "28801",
        ],
        src,
        false,
    );
    invoke(
        &["plan", "-", "--allow", "none", "--retain-seconds", "1"],
        src,
        false,
    );
}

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
        "completed"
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
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn isolated_queries_preserve_typed_input_search_errors_and_caps() {
    let ws = Workspace::new();
    ws.write("jobs.json", r#"[{"ms":20},{"ms":80}]"#);
    ws.write("build.log", "ready\r\nFAILED a\nFAILED b\n");
    let src = r#"type Job = { ms:int }
task report(file:string) needs repo:ReadDir {
    let rows = try repo.json<Job[]>(file)
    let hits = try repo.search("FAILED",inFiles:"*.log")
    return { total: rows.map(r => r.ms).sum(), hits: hits.count() }
}"#;
    let args = [
        "run",
        "-",
        "--isolated",
        "--root",
        ws.path(),
        "--allow",
        "repo.read,repo.search",
        "--args",
        r#"{"file":"jobs.json"}"#,
    ];
    assert_eq!(
        invoke(&args, src, true),
        super::json!({"total":100,"hits":2})
    );
    let err = invoke(&[&args[..], &["--max-calls", "1"]].concat(), src, false);
    assert!(
        err["error"].as_str().unwrap().contains("call budget"),
        "{err}"
    );
    let err = invoke(
        &args,
        &src.replace(
            "try repo.json<Job[]>(file)",
            "try repo.json<Job[]>(\".env\")",
        ),
        false,
    );
    assert_eq!(err["phase"], "privacy", "{err}");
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
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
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

#[cfg(any(unix, windows))]
fn journal() -> Workspace {
    let d = Workspace::new();
    fs::remove_dir(&d.0).unwrap();
    assert_eq!(run(&["journal", "init", d.path()])["created"], true);
    d
}

#[test]
#[cfg(any(unix, windows))]
fn journal_initialization_is_exclusive_and_preserves_existing_data() {
    let original = Workspace::new();
    original.write("keep", "unchanged");
    invoke(&["journal", "init", original.path()], "", false);
    assert_eq!(
        fs::read_to_string(original.0.join("keep")).unwrap(),
        "unchanged"
    );
    let d = journal();
    invoke(&["journal", "init", d.path()], "", false);
    assert_eq!(run(&["prune", "--journal", d.path()])["removed"], 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&d.0).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::set_permissions(&d.0, fs::Permissions::from_mode(0o755)).unwrap();
        invoke(&["prune", "--journal", d.path()], "", false);
    }
    #[cfg(windows)]
    invoke(&["prune", "--journal", original.path()], "", false);
}

#[test]
#[cfg(any(unix, windows))]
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
    assert_eq!(plan["effectContracts"]["out.create"], "change");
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
