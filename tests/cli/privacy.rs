use super::{invoke, run, Workspace};
use serde_json::{json, Value};
use std::fs;

#[test]
fn compiler_diagnostics_and_nonliteral_source_remain_readable() {
    let ws = Workspace::new();
    for (ext, diagnostic, code) in [
        (
            "rs",
            include_str!("../../bench/privacy/diagnostics/rust.json"),
            "struct Login { password: String }\nlet token = lexer.next();",
        ),
        (
            "py",
            include_str!("../../bench/privacy/diagnostics/python.json"),
            "def parse(password: str):\n    token = lexer.next()",
        ),
        (
            "ts",
            include_str!("../../bench/privacy/diagnostics/typescript.json"),
            "interface Login { password: string }\nconst token = lexer.next();",
        ),
        (
            "go",
            include_str!("../../bench/privacy/diagnostics/go.json"),
            "token := lexer.Next()",
        ),
    ] {
        for (file, text) in [
            (format!("lexer.{ext}"), code.to_owned()),
            (
                "build.log".into(),
                serde_json::from_str::<String>(diagnostic).unwrap(),
            ),
        ] {
            ws.write(&file, &text);
            let expr = format!("repo.read({}).text", json!(file));
            assert_eq!(run(&["eval", &expr, "--root", ws.path()]), text);
        }
    }
    ws.write("lexer.rs", "let token = lexer.next();");
    let denied = invoke(
        &[
            "eval",
            r#"repo.read("lexer.rs")"#,
            "--root",
            ws.path(),
            "--strict-privacy",
        ],
        "",
        false,
    );
    assert_eq!(denied["phase"], "privacy");
}

#[test]
fn redaction_precedes_ranges_matching_and_report_writes() {
    let ws = Workspace::new();
    let out = Workspace::new();
    let canary = "Planted_Canary_73";
    for (name, assignment) in [
        ("code.rs", "let password = \"Planted_Canary_73\";"),
        ("code.py", "api_key = 'Planted_Canary_73'"),
        ("code.ts", "const token: string = \"Planted_Canary_73\";"),
        ("code.go", "password := \"Planted_Canary_73\""),
    ] {
        ws.write(name, format!("header\n{assignment}\nvisible\n"));
        for expr in [
            format!("repo.read({})", json!(name)),
            format!("repo.lines({},2,3)", json!(name)),
            format!("repo.tail({},2)", json!(name)),
        ] {
            let doc = run(&["eval", &expr, "--root", ws.path()]);
            assert_eq!(doc["redactions"], 1, "{name}");
            assert!(doc["text"].as_str().unwrap().contains("visible"));
            assert!(!doc.to_string().contains(canary));
        }
    }
    for (term, total) in [
        ("visible", 4),
        (canary, 0),
        ("redacted", 0),
        ("Planted.*73", 0),
    ] {
        let expr = format!("repo.search({},regex:true)", json!(term));
        let hits = run(&["eval", &expr, "--root", ws.path()]);
        assert_eq!(hits["total"], total);
        assert_eq!(hits["redactions"], 4);
        assert!(!hits.to_string().contains(canary));
        invoke(
            &["eval", &format!("{expr}.count()"), "--root", ws.path()],
            "",
            false,
        );
    }
    let script = r#"type Report = { text: string, count: int }
        let d = repo.read("code.rs")
        return out.writeJson("report.json", Report {text:d.text, count:d.redactions})"#;
    invoke(
        &["run", "-", "--root", ws.path(), "--write-root", out.path()],
        script,
        true,
    );
    let report: Value =
        serde_json::from_slice(&fs::read(out.0.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["count"], 1);
    assert!(!report.to_string().contains(canary));
}

#[test]
fn blocked_diagnostics_are_safe_and_only_name_explicit_paths() {
    let ws = Workspace::new();
    for (text, category) in [
        (
            "before\n-----BEGIN PRIVATE KEY-----\nPlanted_Canary_73\n-----END PRIVATE KEY-----",
            "privateKey",
        ),
        (
            "before\nlet token = \"ghp_Planted_Canary_73\";",
            "credential",
        ),
        (
            "before\nlet password =\n\"Planted_Canary_73\";",
            "literalCredential",
        ),
        (
            "before\nlet password = \"first\" + \"Planted_Canary_73\";",
            "literalCredential",
        ),
        (
            "before\npassword = '''first\nPlanted_Canary_73\n'''",
            "literalCredential",
        ),
        (
            "before\nlet password = r#\"Planted_Canary_73\"#;",
            "literalCredential",
        ),
        ("before\nperson@example.invalid", "personalData"),
    ] {
        ws.write("code.rs", text);
        for (expr, named) in [
            (r#"repo.read("code.rs")"#, true),
            (r#"repo.tail("code.rs",1)"#, true),
            (r#"repo.read("code" + ".rs")"#, false),
        ] {
            let err = invoke(&["eval", expr, "--root", ws.path()], "", false);
            assert_eq!(err["phase"], "privacy");
            assert_eq!(err["category"], category);
            assert_eq!(err.get("path").is_some(), named);
            assert!(err.get("line").is_none());
            assert!(!err.to_string().contains("Planted"));
        }
        let hits = run(&["eval", r#"repo.search("before")"#, "--root", ws.path()]);
        assert_eq!(hits["sensitiveSkipped"], 1);
        assert_eq!(hits["total"], 0);
    }
}

fn python() -> Option<std::path::PathBuf> {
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
fn compiler_source_quotes_survive_real_process_capture() {
    let Some(python) = python() else { return };
    let ws = Workspace::new();
    for name in ["rust", "python", "typescript", "go"] {
        let path = format!("bench/privacy/diagnostics/{name}.json");
        let expected: String = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        ws.write("diagnostic.txt", &expected);
        let input = ws.0.join("diagnostic.txt");
        let args = json!([
            "-I",
            "-B",
            "-c",
            "import sys;sys.stderr.buffer.write(open(sys.argv[1],'rb').read())",
            input
        ]);
        let reply = run(&[
            "eval",
            "tool.run().stderr",
            "--tool",
            python.to_str().unwrap(),
            "--tool-args",
            &args.to_string(),
        ]);
        assert_eq!(reply, expected);
    }
}

#[test]
fn planted_literals_never_reach_reports_or_module_arguments() {
    let Some(python) = python() else { return };
    let status = std::process::Command::new(python)
        .args([
            "-I",
            "-B",
            "bench/privacy/planted.py",
            env!("CARGO_BIN_EXE_jialat"),
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn hidden_ranges_have_no_search_or_cursor_side_channel() {
    let ws = Workspace::new();
    let mut previous = None;
    for planted in ["Short7", "Longer_Planted_Canary_73"] {
        ws.write(
            "data.ts",
            format!("start\nconst token = \"{planted}\"; after\nend\n"),
        );
        let read = |expr| run(&["eval", expr, "--root", ws.path()]);
        let page = read(r#"repo.log("data.ts",finished:true)"#);
        assert_eq!(page["redactions"], 1);
        assert!(!page.to_string().contains(planted));
        let visible = read(r#"repo.search("after")"#);
        assert_eq!(visible["total"], 1);
        assert_eq!(visible["redactions"], 1);
        if let Some(last) = previous {
            assert_eq!(visible, last);
        }
        previous = Some(visible);
        assert_eq!(
            read(r#"repo.search("const .*after",regex:true)"#)["total"],
            0
        );
        let blocked = invoke(
            &[
                "eval",
                r#"repo.read("data.ts")"#,
                "--root",
                ws.path(),
                "--strict-privacy",
            ],
            "",
            false,
        );
        assert_eq!(blocked["category"], "literalCredential");
        assert!(!blocked.to_string().contains(planted));
    }
}
