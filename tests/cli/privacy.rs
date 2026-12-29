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
fn source_passwords_survive_reads_excerpts_search_and_reports() {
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
            assert_eq!(doc["redactions"], 0, "{name}");
            assert!(doc["text"].as_str().unwrap().contains("visible"));
            assert!(doc.to_string().contains(canary));
        }
    }
    for (term, total) in [
        ("visible", 4),
        (canary, 4),
        ("redacted", 0),
        ("Planted.*73", 4),
    ] {
        let expr = format!("repo.search({},regex:true)", json!(term));
        let hits = run(&["eval", &expr, "--root", ws.path()]);
        assert_eq!(hits["total"], total);
        assert!(hits.get("redactions").is_none());
        assert_eq!(
            invoke(
                &["eval", &format!("{expr}.count()"), "--root", ws.path()],
                "",
                true,
            ),
            total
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
    assert_eq!(report["count"], 0);
    assert!(report.to_string().contains(canary));
}

#[test]
fn source_composition_keeps_each_inputs_origin() {
    let ws = Workspace::new();
    ws.write("a.py", "password = 'demo'\nuser\n");
    ws.write("part.ini", "demo");
    ws.write("a.log", "password = 'demo'");
    let go = |s: &str, ok| invoke(&["run", "-", "--root", ws.path()], s, ok);
    let prefix = r#"let lines = repo.read("a.py").text.lines()
let l = lines[0]
"#;
    for (expr, expected) in [
        (r#"lines.join("|")"#, "password = 'demo'|user"),
        (r#""a.py: {l}""#, "a.py: password = 'demo'"),
        (r#""a.py: " + l.trim()"#, "a.py: password = 'demo'"),
        (r#"("a.py" + ": ") + l"#, "a.py: password = 'demo'"),
        (
            r#"lines.map(s => s.trim()).join(" / ")"#,
            "password = 'demo' / user",
        ),
        (
            r#"repo.search("demo",inFiles:"*.py").map(h => "{h.path}:{h.line}: {h.text}")[0]"#,
            "a.py:1: password = 'demo'",
        ),
    ] {
        assert_eq!(go(&format!("{prefix}return {expr}"), true), expected);
    }
    for expr in [
        r#"l + repo.read("part.ini").text"#,
        r#"lines.join(repo.read("part.ini").text)"#,
        r#"[l,repo.read("part.ini").text].join("")"#,
        r#"repo.read("a.log").text"#,
        r#""password = '" + repo.read("part.ini").text + "'""#,
        r#"l + "-----BEGIN " + "PRIVATE KEY-----""#,
    ] {
        assert_eq!(
            go(&format!("{prefix}return {expr}"), false)["phase"],
            "privacy"
        );
    }
}

#[test]
fn source_origin_survives_collection_updates_and_helpers() {
    let ws = Workspace::new();
    let out = Workspace::new();
    ws.write("a.py", "  password = 'demo'  \nother\n");
    ws.write("part.ini", "demo");
    let program = r#"function display(s: string): string { return "a.py: {s}" }
        let lines = repo.read("a.py").text.lines().take(1)
        let line = lines[0].trim().split(";")[0]
        let m: Map<string,string> = {}
        m[line] = display(line)
        let copy = m
        copy[line] = repo.read("part.ini").text
        let byLine: Map<string,int> = {}
        for x in lines { byLine[x.trim()] = (byLine.get(x.trim()) ?? 0) + 1 }
        let report = {m, keys:m.keys(), values:m.values(), byLine, copied:copy.get(line)}
        return report"#;
    let args = ["run", "-", "--root", ws.path(), "--write-root", out.path()];
    let result = invoke(&args, program, true);
    let line = "password = 'demo'";
    assert_eq!(result["m"][line], "a.py: password = 'demo'");
    assert_eq!(result["keys"], json!([line]));
    assert_eq!(result["values"][0], result["m"][line]);
    assert_eq!(result["byLine"][line], 1);
    assert_eq!(result["copied"], "demo");
    let save = program.replace(
        "return report",
        r#"return out.writeJson("result.json",report)"#,
    );
    invoke(&args, &save, true);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(out.0.join("result.json")).unwrap()).unwrap(),
        result
    );
    let mixed = program.replace("return report", r#"return line + (copy.get(line) ?? "")"#);
    assert_eq!(invoke(&args, &mixed, false)["phase"], "privacy");
}

#[test]
fn identical_source_text_never_authorizes_other_inputs() {
    let ws = Workspace::new();
    let text = "password = 'example'";
    ws.write("a.py", text);
    for name in [".env", "a.ini", "a.log"] {
        ws.write(name, text);
        let script =
            format!("let first = repo.read(\"a.py\").text\nreturn repo.read({name:?}).text");
        assert_eq!(
            invoke(&["run", "-", "--root", ws.path()], &script, false)["phase"],
            "privacy"
        );
    }
    let Some(python) = python() else { return };
    let args = json!([
        "-I",
        "-B",
        "-c",
        "import sys;sys.stdout.buffer.write(open(sys.argv[1],'rb').read())",
        ws.0.join("a.py")
    ])
    .to_string();
    let script = "let first = repo.read(\"a.py\").text\nreturn tool.run().stdout";
    assert_eq!(
        invoke(
            &[
                "run",
                "-",
                "--root",
                ws.path(),
                "--tool",
                python.to_str().unwrap(),
                "--tool-args",
                &args
            ],
            script,
            false
        )["phase"],
        "privacy"
    );
}

#[test]
fn line_origin_has_no_unique_string_limit() {
    use std::fmt::Write;
    let ws = Workspace::new();
    let mut source = String::new();
    for i in 0..131_073 {
        writeln!(source, "item_{i}").unwrap();
    }
    source.push_str("password = 'last'");
    ws.write("large.py", source);
    assert_eq!(
        run(&[
            "eval",
            r#"repo.read("large.py").text.lines()[131073]"#,
            "--root",
            ws.path()
        ]),
        "password = 'last'"
    );
}

#[test]
fn exemptions_follow_screened_source_only() {
    let ws = Workspace::new();
    assert_eq!(run(&["eval", r#""password=example""#]), "password=example");
    let input = "if user and password:\npassword = 'demo'\n// Basic YTpi\n";
    for ext in [
        "rs", "py", "ts", "go", "js", "jsx", "tsx", "java", "kt", "c", "h", "cpp", "cs", "rb",
        "php", "swift", "jlt",
    ] {
        let path = format!("demo.{ext}");
        ws.write(&path, input);
        let src = format!("repo.read({path:?}).text");
        assert_eq!(run(&["eval", &src, "--root", ws.path()]), input);
        let err = invoke(
            &["eval", &src, "--strict-privacy", "--root", ws.path()],
            "",
            false,
        );
        assert_eq!(err["phase"], "privacy");
    }
    for ext in [
        "sh", "ps1", "bash", "log", "toml", "json", "ini", "yaml", "csv", "cfg", "txt",
    ] {
        let path = format!("config.{ext}");
        ws.write(&path, "password=example");
        let err = invoke(
            &[
                "eval",
                &format!("repo.read({path:?}).text"),
                "--root",
                ws.path(),
            ],
            "",
            false,
        );
        assert_eq!(err["phase"], "privacy");
    }
    ws.write("a.cfg", "pass");
    ws.write("b.cfg", "word=assembled");
    let script = r#"let src = repo.read("demo.py").text
        let value = repo.read("a.cfg").text + repo.read("b.cfg").text
        return {src,value}"#;
    assert_eq!(
        invoke(&["run", "-", "--root", ws.path()], script, false)["phase"],
        "privacy"
    );
    let report = script.replace(
        "return {src,value}",
        r#"return out.writeJson("result.json",{src,value})"#,
    );
    assert_eq!(
        invoke(
            &["run", "-", "--root", ws.path(), "--write-root", ws.path()],
            &report,
            false
        )["phase"],
        "privacy"
    );
    assert!(!ws.0.join("result.json").exists());
    assert_eq!(
        run(&[
            "eval",
            r#"repo.read("demo.py").text.lines()[0]"#,
            "--root",
            ws.path()
        ]),
        "if user and password:"
    );
    assert_eq!(
        run(&[
            "eval",
            r#"repo.search("demo",inFiles:"demo.py").map(h => h.text)"#,
            "--root",
            ws.path()
        ]),
        json!(["password = 'demo'"])
    );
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
        ("before\n+1 555 010 0199", "personalData"),
    ] {
        ws.write("code.txt", text);
        for (expr, named) in [
            (r#"repo.read("code.txt")"#, true),
            (r#"repo.tail("code.txt",1)"#, true),
            (r#"repo.read("code" + ".txt")"#, false),
        ] {
            let err = invoke(&["eval", expr, "--root", ws.path()], "", false);
            assert_eq!(err["phase"], "privacy");
            assert_eq!(err["category"], category);
            assert_eq!(err.get("path").is_some(), named);
            assert_eq!(err.get("line").cloned(), named.then(|| json!(2)));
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
            format!("start\nconst email = \"{planted}@example.invalid\"; after\nend\n"),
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
        assert_eq!(blocked["category"], "personalData");
        assert!(!blocked.to_string().contains(planted));
    }
}

// A bare word after a label is a secret in configuration, logs and prose.
// Only code in a supported source file can treat it as an identifier.
const LABELLED: &[(&str, &str)] = &[
    (
        "app.properties",
        "spring.datasource.password=Planted_Canary_73",
    ),
    ("db.properties", "db.password = Planted_Canary_73"),
    ("job.log", "connecting (password=Planted_Canary_73)"),
    ("job.log", "client.token: Planted_Canary_73"),
    ("setup.txt", "set env var PASSWORD=Planted_Canary_73"),
    ("setup.txt", "let password = Planted_Canary_73"),
    ("setup.txt", "db.password = hunter(73)"),
    ("app.conf", "const api_key = Planted_Canary_73"),
    ("code.py", "# config.password = Planted_Canary_73"),
    ("code.py", "x = 1  # config.password = Planted_Canary_73"),
    (
        "code.py",
        "\"\"\"\nserver.password=Planted_Canary_73\n\"\"\"\nx = 1",
    ),
    ("code.rs", "// config.password = Planted_Canary_73"),
    ("code.ts", "/*\n * config.token = Planted_Canary_73\n */"),
    ("code.go", "var password string = `Planted_Canary_73`"),
];

#[test]
fn bare_words_after_labels_are_secrets_outside_code() {
    let ws = Workspace::new();
    for (name, text) in LABELLED {
        ws.write(name, format!("before\n{text}\n"));
        let quoted = json!(name);
        if matches!(*name, "code.rs" | "code.ts" | "code.go" | "code.py") {
            let expr = format!("repo.read({quoted}).text");
            assert_eq!(
                run(&["eval", &expr, "--root", ws.path()]),
                format!("before\n{text}\n")
            );
            let strict = invoke(
                &["eval", &expr, "--root", ws.path(), "--strict-privacy"],
                "",
                false,
            );
            assert_eq!(strict["phase"], "privacy");
            fs::remove_file(ws.0.join(name)).unwrap();
            continue;
        }
        for expr in [
            format!("repo.read({quoted})"),
            format!("repo.lines({quoted},1,1)"),
            format!("repo.log({quoted},finished:true)"),
            format!("repo.waitText({quoted},\"before\")"),
        ] {
            let err = invoke(&["eval", &expr, "--root", ws.path()], "", false);
            assert_eq!(err["phase"], "privacy", "{expr} {text}");
            assert_eq!(err["category"], "literalCredential", "{expr} {text}");
        }
        let hits = run(&["eval", r#"repo.search("before")"#, "--root", ws.path()]);
        assert_eq!(
            (&hits["total"], &hits["sensitiveSkipped"]),
            (&json!(0), &json!(1))
        );
        fs::remove_file(ws.0.join(name)).unwrap();
    }
}

#[test]
fn labelled_words_in_child_output_are_withheld() {
    let Some(python) = python() else { return };
    let ws = Workspace::new();
    let input = ws.0.join("output.txt");
    for (_, text) in LABELLED
        .iter()
        .filter(|(name, _)| !name.starts_with("code"))
    {
        fs::write(&input, text).unwrap();
        for stream in ["stdout", "stderr"] {
            let code =
                format!("import sys;sys.{stream}.buffer.write(open(sys.argv[1],'rb').read())");
            let args = json!(["-I", "-B", "-c", code, input]).to_string();
            for expr in ["tool.run()", "tool.run().stdout", "tool.run().exitCode"] {
                let err = invoke(
                    &[
                        "eval",
                        expr,
                        "--tool",
                        python.to_str().unwrap(),
                        "--tool-args",
                        &args,
                    ],
                    "",
                    false,
                );
                assert_eq!(err["phase"], "privacy", "{stream} {text}");
            }
        }
    }
}

#[test]
fn typed_source_declarations_and_identifiers_stay_readable() {
    let ws = Workspace::new();
    for (name, text) in [
        ("code.go", "var password string = \"Planted_Canary_73\""),
        ("code.go", "const apiToken string = \"Planted_Canary_73\""),
        (
            "code.ts",
            "class A { password?: string = \"Planted_Canary_73\" }",
        ),
    ] {
        ws.write(name, format!("{text}\nvisible\n"));
        let doc = run(&[
            "eval",
            &format!("repo.read({})", json!(name)),
            "--root",
            ws.path(),
        ]);
        assert_eq!(doc["redactions"], 0, "{text}");
        assert!(doc["text"].as_str().unwrap().contains("visible"));
        assert!(doc.to_string().contains("Planted"));
    }
    for (name, text) in [
        (
            "code.rs",
            "self.token = token;\nlet password = input.password;",
        ),
        ("code.py", "\"\"\"Docs.\"\"\"\nself.token = token"),
        (
            "code.ts",
            "interface A { token?: Lexeme; password?: string }",
        ),
        ("code.go", "func open(password string) error { return nil }"),
    ] {
        ws.write(name, text);
        let expr = format!("repo.read({}).text", json!(name));
        assert_eq!(run(&["eval", &expr, "--root", ws.path()]), text);
    }
}

#[test]
fn addresses_are_masked_in_source_and_refused_elsewhere() {
    let ws = Workspace::new();
    for (name, text, hidden) in [
        (
            "a.rs",
            "// Copyright person@example.invalid\nfn main() {}",
            1,
        ),
        (
            "a.go",
            "// a <person@example.invalid>, b@example.invalid\nvisible",
            2,
        ),
        ("a.py", "# Email: person@example.invalid\nvisible = 1", 1),
        ("c.py", "# password: person@example.invalid", 1),
        (
            "a.ts",
            "const email = \"person@example.invalid\";\nvisible",
            1,
        ),
        (
            "b.ts",
            "const password = \"person@example.invalid\";\nvisible",
            1,
        ),
    ] {
        ws.write(name, text);
        let doc = run(&[
            "eval",
            &format!("repo.read({})", json!(name)),
            "--root",
            ws.path(),
        ]);
        assert_eq!(doc["redactions"], hidden, "{text}");
        assert!(!doc.to_string().contains("example"), "{text}");
    }
    let hits = run(&["eval", r#"repo.search("person@")"#, "--root", ws.path()]);
    assert_eq!(
        (&hits["total"], &hits["redactions"]),
        (&json!(0), &json!(7))
    );
    for (name, text) in [
        ("job.log", "sent to person@example.invalid"),
        ("c.rs", "// https://user:synthetic@example.invalid"),
        ("c.ts", "// ghp_Planted_Canary_73 person@example.invalid"),
    ] {
        ws.write(name, text);
        let expr = format!("repo.read({})", json!(name));
        let err = invoke(&["eval", &expr, "--root", ws.path()], "", false);
        assert_eq!(err["phase"], "privacy", "{text}");
    }
    ws.write("a.rs", "// person@example.invalid");
    let strict = &[
        "eval",
        r#"repo.read("a.rs")"#,
        "--root",
        ws.path(),
        "--strict-privacy",
    ];
    assert_eq!(invoke(strict, "", false)["category"], "personalData");
}

#[test]
fn only_plausible_card_numbers_are_personal_data() {
    let ws = Workspace::new();
    // Published test numbers. The rest fail the checksum or the prefix.
    for card in [
        "4111111111111111",
        "5555 5555 5555 4444",
        "3530-1113-3330-0000",
    ] {
        for text in [
            format!("x {card} y"),
            format!("[{}]", card.replace([' ', '-'], "")),
        ] {
            ws.write("data.json", text);
            let err = invoke(
                &[
                    "eval",
                    r#"repo.read("data.json").text"#,
                    "--root",
                    ws.path(),
                ],
                "",
                false,
            );
            assert_eq!(err["category"], "personalData", "{card}");
        }
    }
    for number in ["4111111111111112", "1000000000000000", "9007199254740992"] {
        ws.write("data.json", format!("[{number}]"));
        for (expr, expected) in [
            (
                r#"repo.read("data.json").text"#,
                json!(format!("[{number}]")),
            ),
            (
                r#"repo.json<int[]>("data.json")"#,
                serde_json::from_str(&format!("[{number}]")).unwrap(),
            ),
        ] {
            assert_eq!(run(&["eval", expr, "--root", ws.path()]), expected);
        }
        let strict = &[
            "eval",
            r#"repo.read("data.json").text"#,
            "--root",
            ws.path(),
            "--strict-privacy",
        ];
        assert_eq!(invoke(strict, "", false)["category"], "personalData");
    }
}

#[test]
fn sensitive_test_failures_keep_counts_without_evidence() {
    let Some(python) = python() else { return };
    let ws = Workspace::new();
    let program = "import sys,pathlib; sys.stdout.buffer.write(pathlib.Path('out').read_bytes()); sys.stderr.buffer.write(pathlib.Path('err').read_bytes()); sys.exit(1)";
    let args = json!(["-I", "-B", "-c", program]).to_string();
    let marker = "Planted_Canary_73";
    let cargo = format!(
        "running 1 test\n---- check stdout ----\nthread 'check' panicked at src/lib.rs:7:14:\n\
        db.password = {marker}\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; \
        0 measured; 0 filtered out; finished in 0.01s\n"
    );
    let tap = format!(
        "not ok 1 - connect\n  error: 'connecting (password={marker})'\n# pass 0\n# fail 1\n"
    );
    let unittest = format!("FAIL: test_db\nAssertionError: client.token: {marker}\nRan 1 test in 0.01s\nFAILED (failures=1)\n");
    let secret = format!("db.password\t= {marker}");
    let report =
        json!({"passed":0,"failed":1,"failures":[{"name":"config","message":secret}]}).to_string();
    let fallback = json!({"passed":0,"failed":1,"details":secret}).to_string();
    for (format, out, err) in [
        ("cargo", cargo, String::new()),
        ("tap", tap, String::new()),
        ("unittest", String::new(), unittest),
        ("json", report, String::new()),
        ("json fallback", fallback, String::new()),
        (
            "split",
            "# pass 0\n# fail 1\nclient.to".to_owned(),
            format!("ken={marker}"),
        ),
    ] {
        ws.write("out", out);
        ws.write("err", err);
        let report = run(&[
            "eval",
            "project.test()",
            "--test-program",
            python.to_str().unwrap(),
            "--project-root",
            ws.path(),
            "--test-args",
            &args,
        ]);
        assert!(
            !report.to_string().contains(marker),
            "sensitive {format} evidence returned"
        );
        assert_eq!(report["withheld"], true, "{format}");
        assert_eq!(report["failed"], 1, "{format}");
        assert_eq!(report["status"], "failed", "{format}");
        assert_eq!(report["run"]["exitCode"], 1, "{format}");
        assert_eq!(report["failures"], json!([]), "{format}");
        assert!(report["stdoutTail"].is_null() && report["stderrTail"].is_null());
    }
}

#[test]
fn tool_checks_json_and_split_labels_before_stream_projection() {
    let Some(python) = python() else { return };
    let ws = Workspace::new();
    let script = "import sys,pathlib; sys.stdout.buffer.write(pathlib.Path(sys.argv[1]).read_bytes()); sys.stderr.buffer.write(pathlib.Path(sys.argv[2]).read_bytes())";
    let args = json!(["-I", "-B", "-c", script, ws.0.join("out"), ws.0.join("err")]).to_string();
    let cmd = [
        "eval",
        "tool.run().stdout",
        "--tool",
        python.to_str().unwrap(),
        "--tool-args",
        &args,
    ];
    let safe = "{\"message\":\"build\\tstarted\"}\n{\"message\":\"build done\"}\n";
    ws.write("out", safe);
    ws.write("err", "");
    assert_eq!(run(&cmd), safe);
    for (out, err) in [
        ("client.to", "ken=Planted_Canary_73"),
        ("word=Planted_Canary_73", "db.pass"),
        (r#"{"reason":"db.password\t=Planted_Canary_73"}"#, ""),
        (
            "starting\n{\"message\":\"db.password\\t=Planted_Canary_73\"}\n",
            "",
        ),
        (r#"{"message":"db.pass"#, r#"word\t=Planted_Canary_73"}"#),
        (
            r#"{"message":"db.password\t=Planted_Canary_73","message":"other"}"#,
            "",
        ),
    ] {
        ws.write("out", out);
        ws.write("err", err);
        let result = invoke(&cmd, "", false);
        assert_eq!(result["phase"], "privacy");
    }
}

#[test]
fn a_secret_stored_as_a_name_and_value_pair_is_withheld() {
    let ws = Workspace::new();
    let pw = ["Zq8", "vT2mXw9Lr4"].concat();
    let read = |file: &str, text: &str, ok: bool| {
        ws.write(file, text);
        let expr = format!("repo.read({}).text", json!(file));
        invoke(&["eval", &expr, "--root", ws.path()], "", ok)
    };
    for (file, text) in [
        (
            "a.yaml",
            format!("env:\n  - name: DB_PASSWORD\n    value: {pw}\n"),
        ),
        (
            "a.yaml",
            format!("env:\n  - name: \"DB_PASSWORD\"\n    value: \"{pw}\"\n"),
        ),
        (
            "a.yaml",
            format!("env:\n  - value: {pw}\n    name: DB_PASSWORD\n"),
        ),
        (
            "a.yaml",
            "env:\n  - name: db-password\n    value: |\n      plain words\n".into(),
        ),
        ("a.yaml", "- {name: api.key, value: hunter}\n".into()),
        (
            "a.json",
            format!("{{\n \"name\": \"DB_PASSWORD\",\n \"value\": \"{pw}\"\n}}"),
        ),
        ("a.json", format!(r#"[{{"Key":"api_key","Value":"{pw}"}}]"#)),
        (
            "a.json",
            format!(r#"[{{"value":"{pw}","name":"DB_PASSWORD"}}]"#),
        ),
        (
            "a.json",
            format!(r#"{{"Name":"/prod/db/password","Type":"SecureString","Value":"{pw}"}}"#),
        ),
        (
            "a.json",
            format!(r#"{{"ParameterKey":"DbPassword","ParameterValue":"{pw}"}}"#),
        ),
        (
            "a.log",
            format!(r#"sent {{\"name\":\"DB_PASSWORD\",\"value\":\"{pw}\"}}"#),
        ),
        (
            "a.tf",
            format!("env {{\n  name  = \"DB_PASSWORD\"\n  value = \"{pw}\"\n}}\n"),
        ),
        ("a.xml", format!("<add key=\"DbPassword\" value=\"{pw}\"/>")),
        ("a.xml", format!("<password>{pw}</password>")),
        (
            "a.xml",
            format!("<db.password type=\"x\"><![CDATA[{pw}]]></db.password>"),
        ),
        (
            "a.xml",
            format!("<property>\n<name>db.password</name>\n<value>{pw}</value>\n</property>"),
        ),
        (
            "a.csv",
            format!("name,value\nlevel,debug\ndb_password,{pw}\n"),
        ),
        ("a.csv", "name,value\r\ndb_password,hunter\r\n".into()),
        ("a.csv", format!("user,password,team\nbob,{pw},core\n")),
        ("a.csv", "user,password\nann,\nbob,hunter\n".into()),
        (
            "a.txt",
            format!(" user | password \n------+----------\n bob  | {pw}\n"),
        ),
        (
            "a.md",
            format!("| name | setting |\n|---|---|\n| DB_PASSWORD | {pw} |\n"),
        ),
        (
            "a.json",
            format!(r#"{{"name":"DB_PASSWORD","meta":{{"a":1}},"value":"{pw}"}}"#),
        ),
        (
            "a.json",
            format!(
                r#"{{"name":"DB_PASSWORD","note":"{}","value":"{pw}"}}"#,
                "x ".repeat(400)
            ),
        ),
        (
            "a.yaml",
            format!("- name: DB_PASSWORD\n  tags:\n    - a\n  value: {pw}\n"),
        ),
        (
            "a.json",
            format!(r#"{{"name":"DB_PASSWORD_PROD","value":"{pw}"}}"#),
        ),
        (
            "a.yaml",
            format!("- name: MYSQL_ROOT_PASS\n  value: {pw}\n"),
        ),
        ("a.conf", format!("MYSQL_ROOT_PASS={pw}\n")),
        ("a.conf", format!("DB_PASSWORD_PROD={pw}\n")),
        ("a.json", format!(r#"{{"SecretString":"{pw}"}}"#)),
        ("a.json", format!(r#"[["DB_PASSWORD","{pw}"]]"#)),
        ("a.txt", format!("FROM x\nENV DB_PASSWORD {pw}\n")),
        (
            "a.csv",
            format!("user,password\n{}b,{pw}\n", "a,\n".repeat(30)),
        ),
        ("a.py", format!("os.environ[\"DB_PASSWORD\"] = \"{pw}\"\n")),
        ("a.py", format!("env = [(\"DB_PASSWORD\", \"{pw}\")]\n")),
        ("a.js", format!("cfg.set(\"db.password\", \"{pw}\")\n")),
        ("a.go", format!("m[\"password\"] = \"{pw}\"\n")),
        (
            "a.toml",
            format!("a = \"Ann <ann@example.org>\"\nb = \"bob@example.org:{pw}\"\n"),
        ),
        (
            "a.toml",
            format!("a = \"Ann <ann@example.org>\"\npassword = \"{pw}\"\n"),
        ),
        (
            "a.json",
            format!(r#"{{"label":"DB password","text":"{pw}"}}"#),
        ),
        (
            "a.json",
            format!(r#"{{"id":"db_password","value":"{pw}"}}"#),
        ),
        (
            "a.json",
            format!(r#"[1,{{"name":"password","content":"{pw}"}}]"#),
        ),
        (
            "a.ts",
            format!("const env = [{{ name: \"DB_PASSWORD\", value: \"{pw}\" }}];"),
        ),
        (
            "a.go",
            format!("env := []E{{{{Name: \"DB_PASSWORD\", Value: \"{pw}\"}}}}"),
        ),
    ] {
        if matches!(file, "a.py" | "a.js" | "a.go" | "a.ts") {
            assert_eq!(read(file, &text, true), text);
            let expr = format!("repo.read({}).text", json!(file));
            let strict = invoke(
                &["eval", &expr, "--root", ws.path(), "--strict-privacy"],
                "",
                false,
            );
            assert_eq!(strict["phase"], "privacy");
            continue;
        }
        let err = read(file, &text, false);
        assert_eq!(err["phase"], "privacy", "{file}: {text}");
        assert!(!err.to_string().contains(&pw), "{file}: {text}");
    }
    for (file, text) in [
        ("b.yaml", "env:\n  - name: LOG_LEVEL\n    value: debug\n  - name: DB_PASSWORD\n    valueFrom:\n      secretKeyRef:\n        name: db\n        key: password\n  - name: MODE\n    value: fast\n"),
        ("b.yaml", "- name: DB_PASSWORD\n  value: ${DB_PASSWORD}\n"),
        ("b.yaml", "- name: DB_PASSWORD\n  value: \"\"\n"),
        ("b.json", r#"[{"name":"password","type":"string","value":null},{"name":"mode","value":"fast"}]"#),
        ("b.json", r#"[{"name":"max_tokens","value":4096},{"key":"tokenizer","value":"cl100k"}]"#),
        ("b.xml", "<password></password><mode>fast</mode>"),
        ("b.csv", "name,value\nmode,fast\n"),
        ("b.md", "| field | type |\n|---|---|\n| password | string |\n| token | the session token |\n"),
        ("b.txt", "Reset the password, then sign in.\nCheck the token, too.\n"),
        ("b.ts", "const field = { name: \"password\", value: form.password };"),
        ("b.rs", "fn next(name: &str) -> Vec<Token> { lex(name) }"),
    ] {
        assert_eq!(read(file, text, true), text, "{file}");
    }
    let rows = format!(r#"{{"rows":[{{"name":"DB_PASSWORD","value":"{pw}"}}]}}"#);
    let src = "type R = { name: string, value: string }\ntask t(rows: R[]) { return rows.map(r => r.value) }";
    let err = invoke(&["run", "-", "--args", &rows], src, false);
    assert!(!err.to_string().contains(&pw), "{err}");
}

#[test]
fn an_author_address_does_not_hide_the_whole_document() {
    let ws = Workspace::new();
    let text = "[package]\nname = \"demo\"\nauthors = [\"Ann <ann@example.org>\"]\n";
    ws.write("Demo.toml", text);
    let page = run(&["eval", "repo.read(\"Demo.toml\").text", "--root", ws.path()]);
    assert_eq!(page, text.replace("ann@example.org", "[redacted]"));
}

#[test]
fn source_syntax_and_ordinary_basic_prose_are_readable() {
    let ws = Workspace::new();
    let mut blocked = vec![];
    for (index, (file, text)) in [
        ("flags.rs", "pub const NETWORK_TOKEN: u32 = 13;"),
        ("flags.rs", "pub const DNS_TOKEN: PCWSTR = w!(\"DNS\");"),
        ("flags.rs", "pub pw_passwd: *mut c_char,"),
        ("flags.rs", "let token = match input {"),
        ("parse.py", "if account and password:\n    pass"),
        ("parse.py", "elif token == 'def':\n    pass"),
        ("parse.py", "self.password = settings['password']"),
        ("parse.py", "user, sep, password = info.partition(':')"),
        ("parse.py", "def request(prompt='Password: ', stream=None):"),
        ("parse.py", "# token = 1*tchar"),
        ("lexer.ts", "// Basic non-blocking example."),
        ("parse.go", "// Basic configuration."),
        ("notes.txt", "Basic non-blocking example."),
        ("notes.txt", "Basic configuration is ready."),
    ]
    .into_iter()
    .enumerate()
    {
        ws.write(file, format!("before\n{text}\nafter\n"));
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args([
                "eval",
                &format!("repo.read({file:?}).text"),
                "--root",
                ws.path(),
            ])
            .output()
            .unwrap();
        if !out.status.success() || !String::from_utf8_lossy(&out.stdout).contains("after") {
            blocked.push(index);
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn strict_source_and_default_external_keep_literals_and_auth_headers_private() {
    let ws = Workspace::new();
    for (file, text, marker) in [
        (
            "binding.rs",
            "pub const ACCESS_TOKEN: PCWSTR = w!(\"Canary73\");",
            "Canary73",
        ),
        (
            "binding.rs",
            "pub const ACCOUNT_TOKEN: u64 = 12345678;",
            "12345678",
        ),
        ("config.py", "if password == 'Canary73':", "Canary73"),
        (
            "config.py",
            "self.password = settings['Canary73']",
            "Canary73",
        ),
        ("config.py", "password = get_value('Canary73')", "Canary73"),
        ("config.py", "# password = Canary73", "Canary73"),
        ("notes.txt", "Authorization: Basic dGVzdDph", "dGVzdDph"),
        ("config.ts", "// Basic dGVzdDph", "dGVzdDph"),
        ("notes.txt", "Basic YTpi", "YTpi"),
        ("config.env.txt", "password = 123", "123"),
    ] {
        ws.write(file, text);
        let expr = format!("repo.read({file:?}).text");
        let mut args = vec!["eval", expr.as_str(), "--root", ws.path()];
        if file.ends_with(".rs") || file.ends_with(".py") || file.ends_with(".ts") {
            assert_eq!(run(&args), text);
            args.push("--strict-privacy");
        }
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains(marker),
            "{file}"
        );
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(marker),
            "{file}"
        );
    }
}

#[test]
fn version_pins_and_variables_in_code_are_not_secrets() {
    let ws = Workspace::new();
    for (file, text, ok) in [
        ("requirements.txt", "tiktoken==0.14.0\n", true),
        ("notes.md", "Install `tiktoken==0.14.0` first.", true),
        (
            "run.py",
            "meta = dict(n=1, token=token.version, m=2)\n",
            true,
        ),
        ("run.py", "if password == saved:\n    pass\n", true),
        ("requirements.txt", "password==hunter22\n", false),
        ("requirements.txt", "password=0.14.0\n", false),
        ("requirements.txt", "password==0.14.0x9\n", false),
        ("run.py", "# token=abcdefgh, old\n", true),
        ("run.py", "x = \"n=1, token=abcdefgh, m\"\n", true),
        ("app.conf", "n=1, token=abcdefgh, m=2\n", false),
    ] {
        ws.write(file, text);
        let expr = format!("repo.read({}).text", json!(file));
        let got = invoke(&["eval", &expr, "--root", ws.path()], "", ok);
        assert_eq!(
            if ok { got } else { got["phase"].clone() },
            if ok { text } else { "privacy" },
            "{text}"
        );
    }
}

#[test]
fn separate_entries_and_plain_references_remain_readable() {
    let ws = Workspace::new();
    let cases = [
        ("demo.xml", r#"<root><entry><name>DB_PASSWORD</name><value/></entry><entry><name>STATUS</name><value>ready</value></entry></root>"#),
        ("demo.xml", r#"<entry><value><![CDATA[${DB_PASSWORD}]]></value><name>DB_PASSWORD</name></entry>"#),
        ("demo.csv", "user,password,host\r\n\"last, first\",\"\",demo\r\n\"multi\nline\",${DB_PASSWORD},local"),
        ("demo.yaml", "env:\n  - name: DB_PASSWORD # documentation\n    value: ${DB_PASSWORD}\n  - name: MODE\n    value: debug"),
        ("demo.yaml", "env:\n  - value: ready\n    name: STATUS\n  - name: DB_PASSWORD\n    value: \"\""),
        ("demo.toml", "[[env]]\nname=\"DB_PASSWORD\" # generated\nvalue=\"${DB_PASSWORD}\"\n[[env]]\nname=\"MODE\"\nvalue=\"fast\""),
        ("Dockerfile", r#"ENV DB_PASSWORD "${DB_PASSWORD}""#),
        ("demo.jsonl", "{\"name\":\"DB_PASSWORD\",\"value\":null}\n{\"name\":\"level\",\"value\":\"info\"}"),
    ];
    for (file, text) in cases {
        ws.write(file, text);
        let expr = format!("repo.read({}).text", json!(file));
        assert_eq!(run(&["eval", &expr, "--root", ws.path()]), text, "{file}");
    }
}
