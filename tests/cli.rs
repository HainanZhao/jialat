use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "jia space-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn invoke(args: &[&str], src: &str, ok: bool) -> Value {
    let mut proc = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .args(args)
        .env("PATH", "")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    proc.stdin
        .take()
        .unwrap()
        .write_all(src.as_bytes())
        .unwrap();
    let out = proc.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !ok {
        assert!(out.stdout.is_empty());
    }
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}
fn run(args: &[&str]) -> Value {
    invoke(args, "", true)
}

#[test]
fn direct_scripts_share_run_options_and_grants() {
    let ws = Workspace::new();
    ws.write("my script.jlt", "return repo.read(\"message.txt\").text");
    ws.write("message.txt", "hello");
    let file = format!("{}/my script.jlt", ws.path());
    assert_eq!(run(&[&file, "--root", ws.path()]), "hello");
    assert_eq!(invoke(&[&file], "", false)["phase"], "authorize");
    assert_eq!(
        run(&["examples/compute.jlt", "--args", r#"{"values":[3,4]}"#]),
        run(&[
            "run",
            "examples/compute.jlt",
            "--args",
            r#"{"values":[3,4]}"#
        ])
    );
    assert_eq!(invoke(&["missing.jlt"], "", false)["phase"], "source");
    for arg in ["--typo.jlt", "typo"] {
        assert!(invoke(&[arg], "", false)["error"]
            .as_str()
            .unwrap()
            .contains("unknown command"));
    }
}

#[test]
fn count_ignores_and_literal_search() {
    let ws = Workspace::new();
    ws.write("src/a.ts", "π parse(parse(\r\nparse(\n");
    ws.write("src/sub/a b.ts", "parse(");
    ws.write("src/.hidden.ts", "parse(");
    ws.write("src/sub/skip.ts", "parse(");
    ws.write("src/sub/.gitignore", "/skip.ts\n");
    ws.write("src/a.js", "parse(");
    ws.write("src/node_modules/x.ts", "parse(");
    ws.write("src/.git/internal.ts", "parse(");
    ws.write(".gitignore", "node_modules/\n");
    let args = r#"{"text":"parse("}"#;
    assert_eq!(
        run(&[
            "run",
            "examples/find.jlt",
            "--args",
            args,
            "--root",
            ws.path()
        ]),
        5
    );
    ws.write("src/bin.ts", b"parse(\nparse(\0");
    let v = run(&[
        "eval",
        r#"repo.search("parse(", inFiles: "src/**/*.ts")"#,
        "--root",
        ws.path(),
    ]);
    assert_eq!(v["total"], 5);
    assert_eq!(v["binarySkipped"], 1);
    assert_eq!(
        v["hits"][1],
        json!({"path":"src/a.ts","line":1,"column":3,"snippet":"π parse(parse("})
    );
    assert_eq!(v["hits"][3]["line"], 2);
}

#[test]
fn incomplete_search_never_returns_an_exact_count() {
    let ws = Workspace::new();
    ws.write("readable.txt", "TODO");
    let args = ["run", "-", "--root", ws.path()];
    for (binary, sensitive) in [(1, 0), (0, 1), (1, 1)] {
        ws.write("blob", if binary == 1 { "TODO\0" } else { "" });
        ws.write(
            "private.txt",
            if sensitive == 1 {
                "TODO\npassword=synthetic"
            } else {
                ""
            },
        );
        for source in [
            r#"return repo.search("TODO").count()"#,
            r#"let h = repo.search("TODO")
               return { n: h.count() }"#,
            r#"let h = repo.search("TODO", regex: true)
               return h.count() == 0"#,
        ] {
            let failure = invoke(&args, source, false);
            assert!(failure["error"]
                .as_str()
                .unwrap()
                .contains("incomplete search"));
            assert!(!failure.to_string().contains("synthetic"));
        }
        for format in [vec![], vec!["--compact"]] {
            let preview = invoke(
                &[args.as_slice(), &format].concat(),
                r#"let h = repo.search("TODO")
                   return h"#,
                true,
            );
            assert_eq!(preview["total"], 1);
            assert_eq!(preview["binarySkipped"], binary);
            assert_eq!(preview["sensitiveSkipped"].as_u64().unwrap_or(0), sensitive);
            assert!(!preview.to_string().contains("synthetic"));
        }
    }
}

#[test]
fn output_is_bounded_but_counts_are_exact() {
    let ws = Workspace::new();
    ws.write("sample.log", "ERROR ERROR\n".repeat(500));
    let v = run(&[
        "eval",
        r#"repo.search("ERROR",inFiles:"**/*.log")"#,
        "--root",
        ws.path(),
    ]);
    assert_eq!(v["total"], 1000);
    assert_eq!(v["truncated"], true);
    assert_eq!(v["hits"].as_array().unwrap().len(), 20);
    assert_eq!(
        run(&[
            "eval",
            r#"repo.search("ERROR").count()"#,
            "--root",
            ws.path()
        ]),
        1000
    );
    assert_eq!(
        run(&["eval", r#"repo.search("NO").count()"#, "--root", ws.path()]),
        0
    );
}
#[test]
fn inspection_and_preflight() {
    let info = run(&["inspect", "examples/latency.jlt"]);
    assert_eq!(info["uses"], json!({"repo":["read"]}));
    assert_eq!(info["kernels"], json!(["excessDelay"]));
    assert_eq!(info["throws"], json!(["DecodeError", "IOError"]));
    let src="task bad() needs repo: ReadDir {\nlet f = try repo.read(\"absent\")\nreturn unknown(f.text)\n}";
    assert_eq!(invoke(&["run", "-"], src, false)["phase"], "check");
    let src="task bad() needs repo: ReadDir {\nlet f = try repo.read(\"absent\")\nreturn try repo.search(f.text)\n}";
    assert_eq!(
        invoke(&["run", "-", "--root", ".", "--allow", "read"], src, false)["phase"],
        "authorize"
    );
    assert_eq!(
        invoke(&["eval", "repo.read(\"file\")"], "", false)["phase"],
        "authorize"
    );
}
#[test]
fn denied_paths() {
    let ws = Workspace::new();
    for path in [
        "../a",
        "/etc/hosts",
        "C:/foo",
        ".git/config",
        "a/../b",
        "a\\b",
    ] {
        let expr = format!("repo.read({})", json!(path));
        assert_eq!(
            invoke(&["eval", &expr, "--root", ws.path()], "", false)["phase"],
            "execute"
        );
    }
}
#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let outer = Workspace::new();
    let ws = Workspace::new();
    outer.write("s.txt", "secret");
    std::os::unix::fs::symlink(&outer.0, ws.0.join("link")).unwrap();
    assert_eq!(
        run(&[
            "eval",
            "repo.search(\"secret\").count()",
            "--root",
            ws.path()
        ]),
        0
    );
    assert_eq!(
        invoke(
            &["eval", "repo.read(\"link/s.txt\")", "--root", ws.path()],
            "",
            false
        )["phase"],
        "execute"
    );
}
#[test]
fn jit_handles_empty_and_nonempty() {
    for (arr, want) in [
        (json!([]), 0.0),
        (json!([2, 3, 4]), 29.0),
        (json!([-0.5, 1.5]), 2.5),
    ] {
        let args = json!({"values":arr}).to_string();
        assert_eq!(
            run(&["run", "examples/compute.jlt", "--args", &args]),
            json!(want)
        );
    }
}
#[test]
fn jit_compiles_source_and_reuses_function() {
    let src = r#"
      function weighted(data: float64[], scale: float64): float64 {
        let score: float64 = 1
        for x in data {
          let y = x * scale
          if y >= 4 {
            score += (y - 1) / 2
          }
        }
        return score
      }
      task score(data: float64[]) {
        let a = weighted(data, 2)
        return weighted(data, a)
      }"#;
    // First pass 1 + 1.5 + 3.5 = 6. Second 1 + 2.5 + 5.5 + 11.5.
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"data":[1,2,4]}"#], src, true),
        json!(20.5)
    );
}
#[test]
fn json_to_jit() {
    let ws = Workspace::new();
    ws.write("data.json", "[90,100,120,135]");
    let args = [
        "run",
        "examples/latency.jlt",
        "--args",
        r#"{"limitMs":100,"path":"data.json"}"#,
        "--root",
        ws.path(),
    ];
    assert_eq!(run(&args), json!(55.0));
    ws.write("data.json", r#"[99,"oops"]"#);
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
}
#[test]
fn rejects_bad_source_and_arguments() {
    for src in [
        "task t() needs repo: ReadDir {return repo.read(\"x\")}",
        "task t() {let x: float64 = \"oops\"\nreturn x}",
        "task t() {let a = 1\nlet a = 2\nreturn a}",
        "function t(p: float64): float64 {p = 12\nreturn p}",
        "function t(p: float64[]): float64 {return p * p}",
    ] {
        assert_eq!(invoke(&["inspect", "-"], src, false)["phase"], "check");
    }
    for bad in [
        "{}",
        r#"{"values":"x"}"#,
        r#"{"values":[true]}"#,
        r#"{"values":[],"extra":1}"#,
    ] {
        assert_eq!(
            invoke(&["run", "examples/compute.jlt", "--args", bad], "", false)["phase"],
            "arguments"
        );
    }
}

#[test]
fn stdin_arguments_and_broken_input() {
    assert_eq!(
        invoke(
            &["run", "examples/compute.jlt", "--args", "-"],
            r#"{"values":[1,-2,3]}"#,
            true
        ),
        json!(14.0)
    );
    let ws = Workspace::new();
    ws.write("bad.log", b"ERROR\n\xff");
    let result = invoke(
        &[
            "eval",
            "repo.search(\"ERROR\").count()",
            "--root",
            ws.path(),
        ],
        "",
        false,
    );
    assert!(result["error"].as_str().unwrap().contains("bad.log"));
}

#[test]
fn report_uses_complete_sorted_file_list_and_creates_once() {
    let ws = Workspace::new();
    let out = Workspace::new();
    for i in 0..150 {
        ws.write(&format!("sub/{i:03}.log"), "log");
    }
    ws.write(".ignore", "skip.log");
    ws.write("skip.log", "longer");
    ws.write("small.log", "xx");
    ws.write("src.txt", "another");
    let info = run(&["inspect", "examples/report.jlt"]);
    assert_eq!(info["defaults"]["minBytes"], 1000000);
    assert_eq!(
        info["uses"],
        json!({"logs":["files"],"reports":["writeJson"]})
    );
    let args = [
        "run",
        "examples/report.jlt",
        "--root",
        ws.path(),
        "--args",
        r#"{"minBytes":3}"#,
        "--write-root",
        out.path(),
    ];
    assert_eq!(invoke(&args[..6], "", false)["phase"], "authorize");
    let preview = run(&args);
    assert_eq!(preview["total"], 150);
    assert_eq!(preview["truncated"], true);
    let file = out.0.join("large.json");
    let data = fs::read(&file).unwrap();
    let rows: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(rows[0], json!({"path":"sub/000.log","bytes":3}));
    assert_eq!(rows[149]["path"], "sub/149.log");
    ws.write("additional.log", "large");
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
    assert_eq!(fs::read(&file).unwrap(), data);
}

#[test]
fn check_all_branches_before_writing() {
    let ws = Workspace::new();
    let src = r#"task test() needs output: WriteDir, os: OS {
        try output.writeJson("x.json", try json.encode(1))
        if false { let d = try os.disk() }
        return true
    }"#;
    let args = ["run", "-", "--write-root", ws.path()];
    assert_eq!(invoke(&args, src, false)["phase"], "authorize");
    assert!(!ws.0.join("x.json").exists());
    let args = ["run", "-", "--write-root", ws.path(), "--os"];
    for bad in ["../bad.json", "sub/file.json", "file.txt", "x:y.json"] {
        assert_eq!(
            invoke(&args, &src.replace("x.json", bad), false)["phase"],
            "authorize"
        );
    }
    assert_eq!(invoke(&args, src, true), true);
}

#[test]
fn record_defaults_decoding_and_comprehensions() {
    let src = r#"type Row = { n: int, active: bool = true }
    task filter(raw: string) {
        let rows = try json.decode<Row[]>(raw)
        return [x.n * 2 for x in rows if x.active and x.n > 0]
    }"#;
    let test = |value: Value, ok| {
        invoke(
            &[
                "run",
                "-",
                "--args",
                &json!({"raw":value.to_string()}).to_string(),
            ],
            src,
            ok,
        )
    };
    assert_eq!(
        test(json!([{"n":-2},{"n":5},{"n":2,"active":false}]), true),
        json!([10])
    );
    for bad in [json!({"x":3}), json!({}), json!({"n":true})] {
        let error = test(json!([{"n":2},bad]), false);
        assert!(error["error"].as_str().unwrap().contains("$[1]."));
    }
    let src = "type Weight = { x: float64 = 3 }\ntask t(w: Weight) {return -w.x / 2.0}";
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"w":{}}"#], src, true),
        json!(-1.5)
    );
}

#[test]
fn typed_control_flow_and_numeric_boundaries() {
    let src = r#"task loop() {
        let values = [2,3,4]
        let total = 0
        for x in values {
            if x == 3 { continue }
            total += x
        }
        let i = 0
        while true {
            if i >= values.count() { break } else { total += values[i] }
            i += 1
        }
        return total
    }"#;
    assert_eq!(invoke(&["run", "-"], src, true), 15);
    assert_eq!(run(&["eval", "false and [1][2] > 0 or not false"]), true);
    assert_eq!(run(&["eval", "[x * x for x in [1,2,3]]"]), json!([1, 4, 9]));
    for expr in [
        "1 / 0",
        "[1][-1]",
        "9223372036854775807 + 1",
        "-9223372036854775808 / -1",
        "-(-9223372036854775808)",
        "[1][1]",
    ] {
        assert_eq!(invoke(&["eval", expr], "", false)["phase"], "execute");
    }
    for bad in [
        "let x = 1\nx = true",
        "break",
        "if true { let x = 2 }\nlet f = x",
        "let x = 1\nif false { let x = 0 }",
    ] {
        assert_eq!(
            invoke(
                &["inspect", "-"],
                &format!("task t() {{\n{bad}\nreturn 1\n}}"),
                false
            )["phase"],
            "check"
        );
    }
}

#[test]
fn numeric_else_accepts_task_arrays() {
    let src = r#"function sum(xs: float64[]): float64 {
        let result = 0
        for x in xs {
            if x < 0 { result += -x } else { result += x }
        }
        return result
    }
    task compute() { return sum([-1.5, 2.0]) }"#;
    assert_eq!(invoke(&["run", "-"], src, true), json!(3.5));
}

#[test]
fn local_os_and_sensor_provider() {
    let ws = Workspace::new();
    let path = ws.0.join("temp");
    ws.write("temp", "42500\n");
    assert_eq!(
        invoke(&["eval", "os.disk()"], "", false)["phase"],
        "authorize"
    );
    let disk = run(&["eval", "os.disk()", "--os", "--os-root", ws.path()]);
    assert!(disk["totalBytes"].as_i64().unwrap() > 0);
    assert!(disk["availableBytes"].as_i64().unwrap() <= disk["freeBytes"].as_i64().unwrap());
    assert_eq!(run(&["info"]), run(&["eval", "os.info()", "--os"]));
    let args = [
        "run",
        "examples/health.jlt",
        "--os",
        "--temperature-file",
        path.to_str().unwrap(),
    ];
    assert_eq!(
        run(&args)["cpu"],
        json!({"available":true,"celsius":[42.5],"source":"file"})
    );
    ws.write("temp", "broken");
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
    ws.write("temp", " ".repeat(129) + "42000");
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
    ws.write(".env", "42000");
    let denied = ws.0.join(".env");
    let mut bad = args;
    bad[4] = denied.to_str().unwrap();
    blocked(&bad, "");
    let cpu = &run(&args[..3])["cpu"];
    let values = cpu["celsius"].as_array().unwrap();
    if cpu["available"] == true {
        assert!(!values.is_empty());
        assert!(values
            .iter()
            .all(|v| v.as_f64().is_some_and(f64::is_finite)));
        assert_eq!(
            cpu["source"],
            if cfg!(target_os = "macos") {
                "macos"
            } else {
                "hwmon"
            }
        );
    } else {
        assert_eq!(
            *cpu,
            json!({"available":false,"celsius":[],"source":"unavailable"})
        );
    }
}

#[test]
fn cron_preview_rejects_injection() {
    let cmd = [
        "run",
        "examples/cron.jlt",
        "--cron-program",
        "/opt/jobs/check",
    ];
    assert_eq!(
        run(&cmd),
        json!({"entry":"0 3 * * * /opt/jobs/check","installed":false,"changed":false})
    );
    for s in [
        "0 24 * * *",
        "*/0 * * * *",
        "* * * * *\nother",
        "@daily",
        "0 1 * * * bad",
    ] {
        let mut args = cmd.to_vec();
        let json = json!({"schedule":s}).to_string();
        args.extend(["--args", &json]);
        assert_eq!(invoke(&args, "", false)["phase"], "execute");
    }
    assert_eq!(
        invoke(
            &[
                "run",
                "examples/cron.jlt",
                "--cron-program",
                "/opt/bin/a%bad"
            ],
            "",
            false
        )["phase"],
        "authorize"
    );
}

#[cfg(unix)]
fn fixture(ws: &Workspace, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    ws.write("client", format!("#!/bin/sh\n{script}\n"));
    let path = ws.0.join("client");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path.to_str().unwrap().into()
}

#[cfg(unix)]
#[test]
fn cron_install_is_separate_idempotent_and_preserves_entries() {
    let ws = Workspace::new();
    let client = fixture(
        &ws,
        r#"case "$1" in
        -l) /bin/cat "$0.table";;
        -) /bin/cat > "$0.table";;
        *) exit 2;;
    esac"#,
    );
    let src = r#"task setup() needs c: Cron {return try c.install("*/5 * * * *")}"#;
    let mut args = vec![
        "run",
        "-",
        "--cron-program",
        "/bin/echo",
        "--crontab",
        &client,
    ];
    assert_eq!(invoke(&args, src, false)["phase"], "authorize");
    args.extend(["--install-cron", "0 3 * * *"]);
    assert_eq!(invoke(&args, src, false)["phase"], "authorize");
    args.pop();
    args.push("*/5 * * * *");
    assert_eq!(invoke(&args, src, false)["phase"], "execute");
    assert!(!ws.0.join("client.table").exists());
    ws.write("client.table", "# retain");
    assert_eq!(invoke(&args, src, true)["changed"], true);
    assert_eq!(invoke(&args, src, true)["changed"], false);
    assert_eq!(
        fs::read_to_string(ws.0.join("client.table")).unwrap(),
        "# retain\n*/5 * * * * /bin/echo\n"
    );
}

#[cfg(unix)]
#[test]
fn ssh_uses_fixed_remote_operation_and_validates_response() {
    let ws = Workspace::new();
    let client = fixture(
        &ws,
        r#"[ "$*" = "-T -oBatchMode=yes -oStrictHostKeyChecking=yes -oForwardAgent=no -oClearAllForwardings=yes -oConnectTimeout=5 -- lab jialat info" ] || exit 2
    /bin/cat "$0.response""#,
    );
    ws.write(
        "client.response",
        r#"{"platform":"linux","architecture":"aarch64","parallelism":8}"#,
    );
    let mut args = [
        "run",
        "examples/remote.jlt",
        "--ssh-client",
        &client,
        "--ssh-host",
        "lab",
    ];
    assert_eq!(run(&args)["parallelism"], 8);
    ws.write("client.response", r#"{"platform":"linux"}"#);
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
    let mut custom = args.to_vec();
    custom.extend(["--ssh-config", "relative"]);
    assert_eq!(invoke(&custom, "", false)["phase"], "authorize");
    let config = ws.0.join("ssh config");
    custom[7] = config.to_str().unwrap();
    assert_eq!(invoke(&custom, "", false)["phase"], "authorize");
    ws.write("ssh config", "Host lab");
    fixture(
        &ws,
        r#"[ "$7" = "-F" ] && [ "$8" = "${0%/*}/ssh config" ] && [ "$9" = "--" ] || exit 1
    echo '{"platform":"linux","architecture":"aarch64","parallelism":8}'"#,
    );
    assert_eq!(run(&custom)["parallelism"], 8);
    args[5] = "-bad";
    assert_eq!(invoke(&args, "", false)["phase"], "authorize");
}

#[test]
fn fused_reductions_match_materialized_results_and_refresh_captures() {
    let src = r#"type Result = { total: float64, count: int }
    task summarize(xs: float64[]) {
        let total = 0.0
        let count = 0
        let limits = [-1.0, 0.0, 2.0, 100.0]
        for limit in limits {
            count += [x for x in xs if x > limit].count()
            total += [x * x - limit for x in xs if x >= limit].sum()
        }
        return Result { total, count }
    }"#;
    let reference = src
        .replace("count += [x", "let selected = [x")
        .replace("].count()", "]\ncount += selected.count()")
        .replace("total += [x", "let projected = [x")
        .replace("].sum()", "]\ntotal += projected.sum()");
    let inspect = invoke(&["inspect", "-"], src, true);
    assert_eq!(inspect["kernels"].as_array().unwrap().len(), 2);
    assert_eq!(
        invoke(&["inspect", "-"], &reference, true)["kernels"],
        json!([])
    );
    for xs in [
        json!([]),
        json!([1.0]),
        json!([-5.0, -1.0, 0, 0.25, 1, 2, 3.5, 200]),
    ] {
        let input = json!({"xs":xs}).to_string();
        let args = ["run", "-", "--args", &input];
        assert_eq!(invoke(&args, src, true), invoke(&args, &reference, true));
    }
    assert_eq!(
        invoke(&["eval", "[1.0 / x for x in [0.0]].count()"], "", false)["phase"],
        "execute"
    );
    assert_eq!(
        invoke(&["eval", "[true].sum()"], "", false)["phase"],
        "check"
    );
}

#[test]
fn typed_file_expressions_keep_read_and_decode_contracts() {
    let ws = Workspace::new();
    ws.write("values.json", "[1.0, 99.5, 100, 101.25]");
    let expr = include_str!("../bench/tasks/filter.jlt");
    assert_eq!(run(&["eval", expr, "--root", ws.path()]), 1);
    assert_eq!(
        invoke(
            &["eval", expr, "--root", ws.path(), "--allow", "files"],
            "",
            false
        )["phase"],
        "authorize"
    );
    ws.write("values.json", "[false]");
    assert_eq!(
        invoke(&["eval", expr, "--root", ws.path()], "", false)["phase"],
        "execute"
    );
    let src = r#"task t() needs r: ReadDir {return try r.json<float64[]>("v").sum()}"#;
    let c = invoke(&["inspect", "-"], src, true);
    assert_eq!(c["throws"], json!(["DecodeError", "IOError"]));
    assert_eq!(c["uses"], json!({"r":["read"]}));
}

#[test]
fn saved_scripts_infer_their_contract_and_keep_write_grants() {
    let src = include_str!("../bench/tasks/workflows/triage.jlt");
    let info = invoke(&["inspect", "-"], src, true);
    assert_eq!(info["kind"], "script");
    assert_eq!(info["needs"], json!({"repo":"ReadDir","out":"WriteDir"}));
    assert_eq!(info["uses"], json!({"repo":["read"],"out":["writeJson"]}));
    assert_eq!(info["returns"], "{ rerun: int, tests: int }");
    let ws = Workspace::new();
    let out = Workspace::new();
    assert_eq!(
        invoke(&["run", "-", "--root", ws.path()], src, false)["phase"],
        "authorize"
    );
    let args = ["run", "-", "--root", ws.path(), "--write-root", out.path()];
    ws.write(
        "tests.json",
        r#"[
        {"status":"failed","attempts":2,"name":"retry","quarantined":false},
        {"status":"failed","attempts":3,"name":"exhausted","quarantined":false},
        {"status":"failed","attempts":1,"name":"skip","quarantined":true},
        {"status":"passed","attempts":1,"name":"pass","quarantined":false}]"#,
    );
    assert_eq!(invoke(&args, src, true), json!({"rerun":1,"tests":4}));
    assert_eq!(
        fs::read_to_string(out.0.join("rerun.json")).unwrap(),
        r#"["retry"]"#
    );
    assert_eq!(invoke(&args, src, false)["phase"], "execute");
    for invalid in [
        "return { n: 1, n: 2 }",
        "return json.encode({ h: repo.search(\"x\") })",
        "task explicit() needs r: ReadDir {return { rows: r.files() }}",
    ] {
        assert_eq!(invoke(&["inspect", "-"], invalid, false)["phase"], "check");
    }
}

#[test]
fn flat_rows_preserve_defaults_types_and_error_paths() {
    let ws = Workspace::new();
    let src = r#"type Row = { label: string, score: float64, active: bool = true, cost: int = 1 }
let rows = repo.json<Row[]>("rows.json")
let selected = [x.label for x in rows if x.active and (x.score > 2.0 or x.cost == 3)]
return { rows, selected, first: rows[0] }"#;
    let args = ["run", "-", "--root", ws.path()];
    ws.write("rows.json",r#"[{"lab\u0065l":"a","score":3},{"label":"b","score":1.5,"cost":3},{"label":"c","score":5.0,"active":false}]"#);
    let result = invoke(&args, src, true);
    assert_eq!(result["selected"], json!(["a", "b"]));
    assert_eq!(
        result["first"],
        json!({"label":"a","score":3.0,"cost":1,"active":true})
    );
    assert_eq!(result["rows"][0], result["first"]);
    for (row, key) in [
        (r#"{"score":1}"#, "label"),
        (r#"{"label":"x","score":null}"#, "score"),
        (r#"{"label":"z","score":2,"extra":1}"#, "extra"),
        (r#"{"label":"z","score":1,"active":null}"#, "active"),
    ] {
        ws.write(
            "rows.json",
            format!(r#"[{{"score":3,"label":"ok"}},{row}]"#),
        );
        let error = invoke(&args, src, false);
        assert!(error["error"]
            .as_str()
            .unwrap()
            .contains(&format!("$[1].{key}")));
    }
    ws.write("rows.json", "[] []");
    assert_eq!(invoke(&args, src, false)["phase"], "execute");
}

#[test]
fn native_guards_match_interpreted_filters_and_keep_fallible_effects() {
    let src = r#"task test(xs: float64[], limit: float64) {
        let selected = [x - limit for x in xs if x > limit]
        return { selected, sum: selected.sum() }
    }"#;
    for values in [json!([]), json!([-1.0, 0, 2.0, 4, 5.25])] {
        let input = json!({"xs":values,"limit":2.0}).to_string();
        let args = ["run", "-", "--args", &input];
        let slow = src.replace("x > limit", "x + 0.0 > limit");
        assert_eq!(invoke(&args, src, true), invoke(&args, &slow, true));
    }
    let expr = "[x for x in [0.0, 1.0] if x == 0.0 or 1.0 / x > 0.0]";
    assert_eq!(run(&["eval", expr]), json!([0.0, 1.0]));
    let bad = expr.replace("x == 0.0", "x != 0.0");
    assert_eq!(invoke(&["eval", &bad], "", false)["phase"], "execute");
}

#[test]
fn discovery_and_narrow_read_grants() {
    let tools = run(&["tools"]);
    for kind in [
        "repo", "git", "tool", "out", "os", "remote", "text", "json", "cron",
    ] {
        assert!(tools[kind].is_object());
    }
    assert_eq!(
        run(&["tools", "ReadDir.lines"]),
        json!({"repo":{"lines":"(path: string, first: int, last: int) -> Excerpt"},
            "types":{"Excerpt":"{ first: int, path: string, redactions: int, text: string }"}})
    );
    assert_eq!(invoke(&["tools", "repo.erase"], "", false)["phase"], "cli");
    let ws = Workspace::new();
    ws.write("AGENTS.md", "root");
    ws.write("src/AGENTS.md", "inside");
    ws.write("Cargo.toml", "");
    ws.write(
        "web/package.json",
        r#"{"scripts":{"lint":"lint","test":"test","ignored":false}}"#,
    );
    ws.write("vendor/pyproject.toml", "");
    ws.write(".gitignore", "vendor/");
    ws.write("src/main.rs", "// TODO and FIXME\n");
    ws.write(".git/hidden", "private");
    let eval = |expr| run(&["eval", expr, "--root", ws.path()]);
    let result = run(&["run", "examples/workspace.jlt", "--root", ws.path()]);
    assert_eq!(
        result,
        json!({"manifests":["Cargo.toml","web/package.json"],"instructions":["AGENTS.md","src/AGENTS.md"],"todos":2})
    );
    assert_eq!(
        eval(r#"repo.projects("web")[0].actions"#),
        json!(["lint", "test"])
    );
    assert_eq!(eval(r#"repo.exists("missing/a")"#), false);
    assert_eq!(eval(r#"repo.stat("web").directory"#), true);
    assert_eq!(eval(r#"repo.list("web")[0].path"#), "web/package.json");
    assert_eq!(eval(r#"repo.stat("AGENTS.md").bytes"#), 4);
    for expr in [
        r#"repo.exists("../x")"#,
        r#"repo.stat(".git")"#,
        r#"repo.list("src/..")"#,
        r#"repo.instructions("../file")"#,
    ] {
        assert_eq!(
            invoke(&["eval", expr, "--root", ws.path()], "", false)["phase"],
            "execute"
        );
    }
    assert_eq!(
        invoke(
            &[
                "eval",
                r#"repo.lines("AGENTS.md",1,1)"#,
                "--root",
                ws.path(),
                "--allow",
                "files"
            ],
            "",
            false
        )["phase"],
        "authorize"
    );
}

#[test]
fn ranges_regex_and_text_operations() {
    let ws = Workspace::new();
    ws.write("a.log", "0\r\nπ ERROR 401\r\nERROR 501\n");
    let eval = |expr| run(&["eval", expr, "--root", ws.path()]);
    assert_eq!(
        eval(r#"repo.lines("a.log", first: 2, last: 20)"#),
        json!({"path":"a.log","redactions":0,"first":2,"text":"π ERROR 401\r\nERROR 501\n"})
    );
    assert_eq!(eval(r#"repo.lines("a.log",4,4).text"#), "");
    assert_eq!(
        eval(r#"repo.tail("a.log",1)"#),
        json!({"path":"a.log","redactions":0,"first":3,"text":"ERROR 501\n"})
    );
    let hits = eval(r#"repo.search("ERROR [45]..", regex: true)"#);
    assert_eq!(hits["total"], 2);
    assert_eq!(hits["hits"][0]["column"], 3);
    assert_eq!(eval(r#"repo.search("ERROR [45]..").count()"#), 0);
    assert_eq!(
        eval(r#"text.join(text.lines(repo.read("a.log").text), "|")"#),
        "0|π ERROR 401|ERROR 501"
    );
    assert_eq!(
        eval(r#"text.replace(text.trim(" alpha "), "a", "z")"#),
        "zlphz"
    );
    assert_eq!(eval(r#"text.split("a:b:c", ":")[1]"#), "b");
    assert_eq!(
        eval(
            r#"text.startsWith("file", "fi") and text.endsWith("file", "le") and text.length("🙂") == 1"#
        ),
        true
    );
    for expr in [
        r#"repo.lines("a.log",2,1)"#,
        r#"repo.tail("a.log",0)"#,
        r#"repo.search(".*", regex: true)"#,
        r#"repo.search("(", regex: true)"#,
    ] {
        assert_eq!(
            invoke(&["eval", expr, "--root", ws.path()], "", false)["phase"],
            "execute"
        );
    }
}

#[test]
fn dynamic_json_and_exclusive_outputs() {
    let ws = Workspace::new();
    let out = Workspace::new();
    ws.write("pkg.json", r#"{"scripts":{"build":"xyz","test":null}}"#);
    let eval = |expr| run(&["eval", expr, "--root", ws.path()]);
    assert_eq!(
        eval(r#"json.at(repo.json("pkg.json"),["scripts","build"])"#),
        "xyz"
    );
    assert_eq!(
        eval(r#"json.at(repo.json("pkg.json"),["scripts","test"])"#),
        Value::Null
    );
    assert_eq!(eval(r#"json.stringify([1,2])"#), "[1,2]");
    assert_eq!(
        invoke(
            &[
                "eval",
                r#"json.at(repo.json("pkg.json"),["missing"])"#,
                "--root",
                ws.path()
            ],
            "",
            false
        )["phase"],
        "execute"
    );
    let src = r#"let doc = repo.read("pkg.json")
out.copy(doc, "copy.txt")
return out.create("readme.txt", "hello")"#;
    let args = [
        "run",
        "-",
        "--root",
        ws.path(),
        "--write-root",
        out.path(),
        "--allow-create",
    ];
    assert_eq!(invoke(&args[..6], src, false)["phase"], "authorize");
    assert_eq!(invoke(&args, src, true), "readme.txt");
    assert_eq!(
        fs::read(ws.0.join("pkg.json")).unwrap(),
        fs::read(out.0.join("copy.txt")).unwrap()
    );
    assert_eq!(invoke(&args, src, false)["phase"], "execute");
    assert_eq!(
        invoke(&args, r#"return out.create("../x","x")"#, false)["phase"],
        "authorize"
    );
}

#[test]
fn compact_tables_preserve_order_repeats_and_preview_metadata() {
    let ws = Workspace::new();
    let mut rows = vec![];
    for i in 0..12 {
        rows.push(json!({"path":"directory/file\nname.txt","message":"tab\tquotes \"π\"","done":true,"line":i,"nullable":null}));
    }
    rows.insert(3, rows[2].clone());
    ws.write("data.json", serde_json::to_vec(&rows).unwrap());
    let output = run(&[
        "eval",
        r#"repo.json("data.json")"#,
        "--root",
        ws.path(),
        "--compact",
    ]);
    assert_eq!(output["columns"], json!(["line"]));
    let mut decoded = vec![];
    for group in output["groups"].as_array().unwrap() {
        for row in group["rows"].as_array().unwrap() {
            let mut item = group["fields"].clone();
            item["line"] = row[0].clone();
            decoded.push(item);
        }
    }
    assert_eq!(decoded, rows);
    ws.write("a.log", "error\n".repeat(40));
    let hits = run(&[
        "eval",
        r#"repo.search("error",inFiles:"*.log")"#,
        "--root",
        ws.path(),
        "--compact",
    ]);
    assert_eq!(hits["total"], 40);
    assert_eq!(hits["truncated"], true);
    assert_eq!(
        hits["hits"]["groups"][0]["rows"].as_array().unwrap().len(),
        20
    );
}

#[cfg(unix)]
#[test]
fn approved_tool_captures_both_streams_and_timeout() {
    let ws = Workspace::new();
    let program = fixture(
        &ws,
        r#"echo "$1"
echo "error: test" >&2
exit 7"#,
    );
    let args = [
        "run",
        "examples/diagnostics.jlt",
        "--tool",
        &program,
        "--tool-args",
        r#"["error: $HOME file name"]"#,
        "--tool-cwd",
        ws.path(),
    ];
    assert_eq!(
        run(&args),
        json!({"exitCode":7,"timedOut":false,"complete":true,"errors":["error: $HOME file name","error: test"]})
    );
    assert_eq!(invoke(&args[..2], "", false)["phase"], "authorize");
    assert_eq!(
        invoke(
            &["eval", "tool.run([\"x\"])", "--tool", &program],
            "",
            false
        )["phase"],
        "check"
    );
    let slow = fixture(&ws, "exec /bin/sleep 2");
    let result = run(&["eval", "tool.run()", "--tool", &slow, "--timeout-ms", "25"]);
    assert_eq!(result["timedOut"], true);
    assert_eq!(result["complete"], false);
}

#[test]
fn local_memory_and_uptime() {
    assert_eq!(run(&["eval", "os.memory().totalBytes > 0", "--os"]), true);
    assert_eq!(run(&["eval", "os.uptime() >= 0", "--os"]), true);
}

#[cfg(unix)]
#[test]
fn git_fixture_covers_staged_untracked_and_renamed() {
    let ws = Workspace::new();
    let Some(client) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("git"))
        .find(|p| p.is_absolute() && p.is_file())
    else {
        return;
    };
    let git = |args: &[&str]| {
        let output = Command::new(&client)
            .current_dir(&ws.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-b", "main"]);
    ws.write("old.rs", "one\n");
    ws.write("lib.rs", "a\n");
    ws.write(
        "context.rs",
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}original\n-----END PRIVATE KEY-----\n",
            "unchanged\n".repeat(6)
        ),
    );
    git(&["add", "."]);
    git(&["commit", "-m", "first"]);
    git(&["mv", "old.rs", "new name.rs"]);
    ws.write("lib.rs", "b\n");
    ws.write("-no-option.rs", "extra");
    let eval = |expr| {
        run(&[
            "eval",
            expr,
            "--git-client",
            client.to_str().unwrap(),
            "--git-root",
            ws.path(),
        ])
    };
    assert_eq!(eval("git.branch()"), "main");
    assert_eq!(eval("git.log(1)[0].subject"), "first");
    let changes = eval("git.status()");
    assert!(changes
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["original"] == "old.rs" && v["path"] == "new name.rs"));
    assert_eq!(
        eval(r#"git.changed("**/*.rs", untracked: true)"#),
        json!(["-no-option.rs", "lib.rs", "new name.rs"])
    );
    assert_eq!(eval("git.diff(staged: true).paths"), json!(["new name.rs"]));
    assert_eq!(eval("git.diff().paths"), json!(["lib.rs"]));
    let runner = fixture(
        &ws,
        r#"echo "$1" > ran
echo '{"passed":1,"failed":0}'"#,
    );
    let args = [
        "examples/changed.jlt",
        "--require-permissions",
        "--allow",
        "git.changed,project.test",
        "--git-client",
        client.to_str().unwrap(),
        "--git-root",
        ws.path(),
        "--test-program",
        &runner,
        "--project-root",
        ws.path(),
        "--test-files",
        "**/*.test.ts",
    ];
    assert_eq!(run(&args)["status"], "skipped");
    assert!(!ws.0.join("ran").exists());
    ws.write("new.test.ts", "data");
    git(&["add", "new.test.ts"]);
    assert_eq!(run(&args)["status"], "passed");
    assert_eq!(
        fs::read_to_string(ws.0.join("ran")).unwrap(),
        format!("{}\n", ws.0.join("new.test.ts").display())
    );
    ws.write(".env", "arbitrary synthetic test data");
    git(&["add", ".env"]);
    blocked(
        &[
            "eval",
            "git.diff(staged: true)",
            "--git-client",
            client.to_str().unwrap(),
            "--git-root",
            ws.path(),
        ],
        "",
    );
    assert!(!eval("git.status()").to_string().contains(".env"));
    ws.write(
        "context.rs",
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}Planted_Canary_73\n-----END PRIVATE KEY-----\n",
            "unchanged\n".repeat(6)
        ),
    );
    blocked(
        &[
            "eval",
            r#"git.diff("context.rs")"#,
            "--git-client",
            client.to_str().unwrap(),
            "--git-root",
            ws.path(),
        ],
        "",
    );
}

#[test]
fn grouping_precedes_preview_and_does_not_affect_saved_data() {
    let ws = Workspace::new();
    let out = Workspace::new();
    let rows:Vec<_>=(1..=90).map(|line|json!({"line":line,"message":"shared message across all these diagnostics","path":"src/main.rs"})).collect();
    ws.write("input.json", serde_json::to_vec(&rows).unwrap());
    let src = r#"let data = repo.json("input.json")
out.writeJson("original.json", data)
return data"#;
    let value = invoke(
        &[
            "run",
            "-",
            "--root",
            ws.path(),
            "--write-root",
            out.path(),
            "--compact",
        ],
        src,
        true,
    );
    assert_eq!(value["groups"][0]["rows"].as_array().unwrap().len(), 90);
    let saved: Value =
        serde_json::from_slice(&fs::read(out.0.join("original.json")).unwrap()).unwrap();
    assert_eq!(saved, json!(rows));
}

#[cfg(unix)]
#[test]
fn remote_memory_uses_fixed_arguments_and_rejects_wrong_types() {
    let ws = Workspace::new();
    let client = fixture(
        &ws,
        r#"case "$*" in
    *"lab jialat eval 'os.memory()' --os") /bin/cat "$0.response";;
    *) exit 1;;
esac"#,
    );
    let args = [
        "eval",
        "remote.memory().availableBytes",
        "--ssh-client",
        &client,
        "--ssh-host",
        "lab",
    ];
    ws.write(
        "client.response",
        r#"{"totalBytes":32,"usedBytes":17,"availableBytes":15}"#,
    );
    assert_eq!(run(&args), 15);
    ws.write(
        "client.response",
        r#"{"totalBytes":32,"usedBytes":17,"availableBytes":"15"}"#,
    );
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
}

#[test]
fn helpers_check_all_paths_and_keep_their_own_locals() {
    let src = r#"function classify(x: int, delta: int = 1) {
        let total = x + delta
        if total == 0 { return "zero" }
        return "value {{ {total} }}"
    }
    function twice(x: float64): float64 {return x * 2}
    let total = 97
    return { a: classify(-1), b: classify(delta: 2, x: 3), total, c: twice(3) }"#;
    let info = invoke(&["inspect", "-"], src, true);
    assert_eq!(info["kernels"], json!(["twice"]));
    assert_eq!(info["interpreted"], json!(["classify"]));
    assert_eq!(
        invoke(&["run", "-"], src, true),
        json!({"a":"zero","b":"value { 5 }","total":97,"c":6.0})
    );
    for bad in [
        src.replace("delta: 2, x: 3", "2, x: 3"),
        src.replace("delta: 2", "other: 2"),
        src.replace("\"zero\"", "1"),
        src.replace("classify(-1)", "classify(true)"),
        "function a() {return b()}\nfunction b() {return a()}\nreturn a()".into(),
    ] {
        assert_eq!(invoke(&["inspect", "-"], &bad, false)["phase"], "check");
    }
}

#[test]
fn helper_grants_are_transitive_and_recovery_does_not_catch_traps() {
    let ws = Workspace::new();
    let src = r#"function load(input: ReadDir): string throws IOError {
        let file = try input.read("notes.txt")
        return file.text
    }
    function preview(input: ReadDir): string {
        return load(input) catch error => "Unavailable {error.code}"
    }
    task view() needs data: ReadDir {return preview(data)}"#;
    let info = invoke(&["inspect", "-"], src, true);
    assert_eq!(info["uses"], json!({"data":["read"]}));
    assert_eq!(info["throws"], json!([]));
    let args = ["run", "-", "--root", ws.path()];
    assert_eq!(invoke(&args[..2], src, false)["phase"], "authorize");
    assert_eq!(
        invoke(
            &["run", "-", "--root", ws.path(), "--allow", "files"],
            src,
            false
        )["phase"],
        "authorize"
    );
    assert_eq!(invoke(&args, src, true), "Unavailable IOError");
    ws.write("notes.txt", "ready");
    assert_eq!(invoke(&args, src, true), "ready");
    for bad in [
        src.replace(" throws IOError", ""),
        src.replace("try input", "input"),
        src.replace("preview(data)", "load(data)"),
    ] {
        assert_eq!(invoke(&["inspect", "-"], &bad, false)["phase"], "check");
    }
    let src = r#"function require(x: int): int throws DecodeError {
        if x < 0 { throw DecodeError("negative") }
        return 1 / x
    }
    return require(-1) catch err => 5"#;
    assert_eq!(invoke(&["run", "-"], src, true), 5);
    assert_eq!(
        invoke(
            &["run", "-"],
            &src.replace("require(-1)", "require(0)"),
            false
        )["phase"],
        "execute"
    );
}

#[test]
fn variants_have_checked_wire_format_and_exhaustive_matching() {
    let ws = Workspace::new();
    ws.write("request.json", r#"{"id":7,"name":"Ada"}"#);
    assert_eq!(
        run(&["examples/input.jlt", "--root", ws.path()]),
        json!({"id":7,"name":"Ada","limit":10})
    );
    let src=include_str!("../examples/input.jlt").split("task readRequest").next().unwrap().to_owned()
        + "task view(reply: Reply) {return [describe(reply), describe(Missing(9)), describe(Found(name: \"A\"))]}";
    let args = [
        "run",
        "-",
        "--args",
        r#"{"reply":{"kind":"Found","name":"Ada"}}"#,
    ];
    assert_eq!(invoke(&args, &src, true), json!(["Ada", "Missing 9", "A"]));
    for bad in [
        src.replace("Missing(id) => \"Missing {id}\"", ""),
        src.replace("Missing(id) =>", "Found(id) =>"),
        src.replace("Missing(9)", "Missing(true)"),
    ] {
        assert_eq!(invoke(&["inspect", "-"], &bad, false)["phase"], "check");
    }
    for data in [
        r#"{"reply":{"kind":"Other"}}"#,
        r#"{"reply":{"kind":"Missing","id":"no"}}"#,
        r#"{"reply":{"kind":"Found","name":"Ada","extra":1}}"#,
    ] {
        assert_eq!(
            invoke(&["run", "-", "--args", data], &src, false)["phase"],
            "arguments"
        );
    }
}

#[test]
fn nested_arrays_nullable_defaults_and_short_circuiting() {
    let src = r#"type User = { name: string? = null }
    function title(name: string?): string {
        if name != null {return text.trim(name)}
        return "Untitled"
    }
    task read(users: User[], matrix: int[][], index: int = 9) {
        let name = users.get(index)?.name
        return { names: [title(u.name) for u in users], title: name ?? "empty", value: matrix[0].get(0) ?? (1 / 0) }
    }"#;
    let data = r#"{"users":[{},{"name":" A "}],"matrix":[[4]]}"#;
    assert_eq!(
        invoke(&["run", "-", "--args", data], src, true),
        json!({"names":["Untitled","A"],"title":"empty","value":4})
    );
    assert_eq!(
        invoke(&["inspect", "-"], &src.replace("?.name", ".name"), false)["phase"],
        "check"
    );
    assert_eq!(
        invoke(
            &["inspect", "-"],
            &src.replace("?? \"empty\"", "?? 9"),
            false
        )["phase"],
        "check"
    );
    assert_eq!(run(&["eval", "[1,2].get(-1) ?? 7"]), 7);
}

#[test]
fn cleanup_report_can_list_without_reading_or_writing() {
    let ws = Workspace::new();
    let file = ws.0.join("bundle.js");
    fs::File::create(&file)
        .unwrap()
        .set_len(10 * 1024 * 1024)
        .unwrap();
    ws.write("small.js", "original");
    let info = run(&["inspect", "examples/cleanup.jlt"]);
    assert_eq!(info["uses"], json!({"repo":["files"]}));
    assert_eq!(
        run(&[
            "examples/cleanup.jlt",
            "--root",
            ws.path(),
            "--allow",
            "files"
        ]),
        json!([{"path":"bundle.js","bytes":10485760}])
    );
    let edited = r#"function extra(input: ReadDir): string throws IOError {
        return try input.read("small.js").text
    }
    out.create("attempted", "unexpected")
    if false { let data = extra(repo) }
    return repo.files(minBytes: 10485760)"#;
    let error = invoke(
        &[
            "run",
            "-",
            "--root",
            ws.path(),
            "--allow",
            "repo.files,out.create",
            "--write-root",
            ws.path(),
            "--allow-create",
        ],
        edited,
        false,
    );
    assert_eq!(
        error,
        json!({"phase":"authorize","error":"denied permission 'repo.read'"})
    );
    assert!(!ws.0.join("attempted").exists());
    assert_eq!(
        fs::read_to_string(ws.0.join("small.js")).unwrap(),
        "original"
    );
    assert_eq!(file.metadata().unwrap().len(), 10485760);
}

#[test]
fn named_tasks_infer_only_reachable_handles_and_propagate_errors() {
    let ws = Workspace::new();
    ws.write("samples.json", "[1,4,9]");
    let source = r#"task overBudget(path: string, limit: int) {
  return repo.json<int[]>(path).filter(x => x > limit).count()
}"#;
    let report = invoke(&["inspect", "-"], source, true);
    assert_eq!(report["needs"], json!({"repo":"ReadDir"}));
    assert_eq!(report["permissions"]["required"], json!(["repo.read"]));
    assert_eq!(report["returns"], "int");
    let args = [
        "run",
        "-",
        "--root",
        ws.path(),
        "--args",
        r#"{"path":"samples.json","limit":3}"#,
        "--allow",
        "repo.read",
    ];
    assert_eq!(invoke(&args, source, true), 2);
    assert_eq!(
        invoke(&["schema", "-"], source, true)["requiredPermissions"],
        json!(["repo.read"])
    );
    invoke(&["inspect", "-", "--require-permissions"], source, false);
    invoke(
        &["inspect", "-"],
        &format!("permissions {{ repo.files }}\n{source}"),
        false,
    );
    let indirect = r#"function count(dir: ReadDir) throws IOError { return try dir.files().count() }
task check() {
  out.writeJson("report.json", 1)
  if false { return count(repo) }
  return 0
}"#;
    let error = invoke(
        &[
            "run",
            "-",
            "--write-root",
            ws.path(),
            "--root",
            ws.path(),
            "--allow",
            "out.writeJson",
        ],
        indirect,
        false,
    );
    assert!(
        error["error"].as_str().unwrap().contains("repo.files"),
        "{error}"
    );
    assert!(!ws.0.join("report.json").exists());
    let local = r#"task collect(repo: string) {
        let out: string[] = []
        out.push(repo.trim())
        return out
    }"#;
    assert_eq!(
        invoke(
            &[
                "run",
                "-",
                "--args",
                r#"{"repo":" ok "}"#,
                "--allow",
                "none"
            ],
            local,
            true
        ),
        json!(["ok"])
    );
}

#[test]
fn permissions_constrain_helpers_and_cannot_grant_host_access() {
    let src = r#"permissions { repo.files }
    function count(input: ReadDir) throws IOError {
        return try input.files().count()
    }
    task check() needs data: ReadDir {
        return try count(data)
    }"#;
    let inspect = [
        "inspect",
        "-",
        "--require-permissions",
        "--allow",
        "repo.files",
    ];
    let report = invoke(&inspect, src, true);
    assert_eq!(
        report["effectContracts"],
        json!({"repo.files":"repeatableRead"})
    );
    assert_eq!(
        report["permissions"],
        json!({"required":["repo.files"],"declared":["repo.files"],"unused":[]})
    );
    assert_eq!(invoke(&["run", "-"], src, false)["phase"], "authorize");
    let extra = src.replace("repo.files", "repo.files, repo.read");
    assert_eq!(
        invoke(&inspect[..2], &extra, true)["permissions"]["unused"],
        json!(["repo.read"])
    );
    for bad in [
        extra,
        src.replace("permissions { repo.files }", ""),
        src.replace("repo.files", "repo.read"),
        src.replace("repo.files", "repo.erase"),
    ] {
        assert_eq!(invoke(&inspect, &bad, false)["phase"], "check");
    }
    let hidden = src.replace(
        "return try input.files()",
        "if false { let f = try input.read(\"x\") }\nreturn try input.files()",
    );
    assert_eq!(
        invoke(&inspect, &hidden, false)["error"],
        "undeclared permission 'repo.read'. Write permissions { repo.files, repo.read }"
    );
    assert_eq!(
        invoke(&inspect, &hidden.replace("repo.files", "repo.json"), false)["error"],
        "unknown permission 'repo.json'. Write permissions { repo.files, repo.read }"
    );
    assert_eq!(
        invoke(
            &inspect,
            &hidden.replace("repo.files", "repo.files,repo.read"),
            false
        )["phase"],
        "authorize"
    );
    for bad in [
        "permissions { repo.files, repo.files }\nreturn 1",
        "permissions { * }\nreturn 1",
        "permissions {}\npermissions {}\nreturn 1",
    ] {
        assert_eq!(invoke(&inspect, bad, false)["phase"], "parse");
    }
    assert_eq!(
        invoke(
            &["run", "-", "--require-permissions", "--allow", "none"],
            "permissions {}\nreturn 3",
            true
        ),
        3
    );
}

#[test]
fn grants_use_resource_kinds_and_reject_unknown_or_cross_handle_access() {
    let src = "task read() needs os: SSH {return try os.info()}";
    let info = invoke(&["inspect", "-"], src, true);
    assert_eq!(info["permissions"]["required"], json!(["remote.info"]));
    assert_eq!(
        invoke(&["inspect", "-", "--allow", "os.info"], src, false)["phase"],
        "authorize"
    );
    for expr in [
        "os.info()",
        "out.create(\"x\",\"text\")",
        "tool.run()",
        "git.branch()",
        "remote.disk()",
        "cron.install(\"* * * * *\")",
    ] {
        let error = invoke(&["eval", expr, "--allow", "files", "--os"], "", false);
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .starts_with("denied permission"),
            "{error}"
        );
    }
    for bad in [
        "",
        "repo.*",
        "repo.files,files",
        "unknown",
        "repo.read,",
        "none,repo.read",
    ] {
        assert_eq!(
            invoke(&["eval", "1", "--allow", bad], "", false)["phase"],
            "authorize"
        );
    }
    assert_eq!(
        invoke(
            &["inspect", "-"],
            "permissions { repo.read }\nreturn repo.json(\"input.json\")",
            true
        )["permissions"]["required"],
        json!(["repo.read"])
    );
}

#[test]
fn review_pin_binds_the_exact_source_even_with_unchanged_permissions() {
    let ws = Workspace::new();
    let src = "permissions { out.create }\nreturn out.create(\"approved.txt\", \"ok\")\n";
    ws.write("task.jlt", src);
    let path = ws.0.join("task.jlt");
    let file = path.to_str().unwrap();
    let review = run(&["inspect", file, "--require-permissions"]);
    let hash = review["sourceHash"].as_str().unwrap();
    assert!(hash.starts_with("sha256:") && hash.len() == 71);
    let args = [
        file,
        "--reviewed",
        hash,
        "--write-root",
        ws.path(),
        "--allow-create",
        "--allow",
        "out.create",
    ];
    ws.write("task.jlt", src.replace("approved", "changed"));
    assert_eq!(invoke(&args, "", false)["phase"], "source");
    assert!(!ws.0.join("changed.txt").exists());
    ws.write("task.jlt", src);
    assert_eq!(run(&args), "approved.txt");
    assert_eq!(fs::read_to_string(ws.0.join("approved.txt")).unwrap(), "ok");
}

#[cfg(unix)]
#[test]
fn tool_timeout_stops_the_group_after_the_leader_exits() {
    let ws = Workspace::new();
    let slow = fixture(
        &ws,
        r#"(/bin/sleep 0.45; echo leaked > late-write) &
exit 0"#,
    );
    let result = run(&[
        "eval",
        "tool.run()",
        "--tool",
        &slow,
        "--tool-cwd",
        ws.path(),
        "--timeout-ms",
        "100",
    ]);
    assert_eq!(result["timedOut"], true);
    std::thread::sleep(std::time::Duration::from_millis(550));
    assert!(!ws.0.join("late-write").exists());
}

fn blocked(args: &[&str], src: &str) {
    let error = invoke(args, src, false);
    assert_eq!(error["phase"], "privacy");
    assert_eq!(error["error"], "sensitive data blocked");
    assert!(error["category"].is_string());
    if let Some(line) = error.get("line") {
        assert!(error["path"].is_string());
        assert!(line.as_u64().is_some_and(|n| n > 0));
    }
}

#[test]
fn private_paths_are_never_read_listed_or_counted() {
    let ws = Workspace::new();
    let paths = [
        ".env",
        ".env.local",
        "server/.ENV.production",
        ".ssh/id_ed25519",
        "token.pem",
        "user.key",
        ".aws/credentials",
        "credentials.json",
        ".npmrc",
        "id_rsa",
    ];
    for path in paths {
        ws.write(path, "opaque synthetic marker");
        for expr in [
            format!("repo.read({}).text", json!(path)),
            format!("repo.stat({})", json!(path)),
            format!("repo.tail({},1)", json!(path)),
        ] {
            blocked(&["eval", &expr, "--root", ws.path()], "");
        }
    }
    ws.write("public.txt", "safe marker");
    let eval = |expr| run(&["eval", expr, "--root", ws.path()]);
    assert_eq!(eval("repo.files().count()"), 1);
    assert_eq!(eval("repo.list().count()"), 2);
    invoke(
        &[
            "eval",
            r#"repo.search("marker").count()"#,
            "--root",
            ws.path(),
        ],
        "",
        false,
    );
    let hits = eval(r#"repo.search("marker")"#);
    assert_eq!(hits["total"], 1);
    assert_eq!(hits["sensitiveSkipped"], paths.len());
    assert!(!hits.to_string().contains("synthetic"));
}

#[test]
fn detected_credentials_and_personal_data_are_blocked_before_projection() {
    let ws = Workspace::new();
    for content in [
        "marker\nDB_PASSWORD=synthetic\ntrailing",
        "marker\n-----BEGIN OPENSSH PRIVATE KEY-----\nsynthetic\n-----END OPENSSH PRIVATE KEY-----",
        "marker\nAuthorization: Bearer synthetic",
        "marker\nhttps://user:synthetic@example.invalid/db",
        "marker\ncontact person@example.invalid",
        "marker\n123-45-6789",
        "marker\n+1 202 555 0198",
        "marker\n4111 1111 1111 1111",
        "marker\nsk-proj-abcdefghijklmnopqrstuvw",
        r#"{"marker":1,"nested":{"apiKey":"synthetic"}}"#,
        r#"{"marker":1,"\u0070assword":"synthetic"}"#,
    ] {
        ws.write("notes.txt", content);
        for expr in [
            r#"repo.read("notes.txt").text"#,
            r#"repo.lines("notes.txt",1,1)"#,
            r#"repo.tail("notes.txt",1)"#,
            r#"text.length(repo.read("notes.txt").text)"#,
            r#"repo.json("notes.txt")"#,
        ] {
            blocked(&["eval", expr, "--root", ws.path()], "");
        }
        let result = run(&["eval", r#"repo.search("marker")"#, "--root", ws.path()]);
        assert_eq!(result["total"], 0);
        assert_eq!(result["hits"], json!([]));
        assert_eq!(result["sensitiveSkipped"], 1);
    }
    blocked(
        &["run", "-", "--root", ws.path()],
        r#"return repo.read("notes.txt") catch err => repo.read("notes.txt")"#,
    );
}

#[test]
fn privacy_guards_apply_to_arguments_compact_output_errors_and_saved_reports() {
    let ws = Workspace::new();
    blocked(
        &["run", "-", "--args", r#"{"password":"synthetic"}"#],
        "task leak(password: string) {return password}",
    );
    blocked(
        &["run", "-", "--compact"],
        r#"return "person" + "@example.invalid""#,
    );
    blocked(
        &["run", "-"],
        r#"task t() {if true {throw IOError("person" + "@example.invalid")}
        return 0}"#,
    );
    blocked(
        &["run", "-", "--write-root", ws.path()],
        r#"return out.writeJson("report.json", "person" + "@example.invalid")"#,
    );
    assert!(!ws.0.join("report.json").exists());
    blocked(
        &["run", "-", "--write-root", ws.path(), "--allow-create"],
        r#"return out.create("notes.txt", "pass" + "word=synthetic")"#,
    );
    assert!(!ws.0.join("notes.txt").exists());
}

#[cfg(unix)]
#[test]
fn tool_streams_are_checked_before_script_access() {
    let ws = Workspace::new();
    let tool = fixture(&ws, "echo DB_PASSWORD=synthetic >&2");
    blocked(&["eval", "tool.run().exitCode", "--tool", &tool], "");
}

#[cfg(unix)]
#[test]
fn project_policy_skips_empty_targets_and_keeps_raw_logs_local() {
    let ws = Workspace::new();
    let program = fixture(
        &ws,
        r#"printf '%s\n' "$@" > launched
echo 'DB_PASSWORD=synthetic'
echo '# pass 2'
echo '# fail 0'"#,
    );
    let run_project = |expr: &str, ok| {
        invoke(
            &[
                "eval",
                expr,
                "--test-program",
                &program,
                "--test-args",
                r#"["fixed"]"#,
                "--project-root",
                ws.path(),
                "--test-files",
                "**/*.test.ts",
            ],
            "",
            ok,
        )
    };
    let skipped = run_project("project.test(targets: [])", true);
    assert_eq!(
        skipped,
        json!({"status":"skipped","passed":0,"failed":0,"run":null,"recognized":false,"failures":[],"withheld":false,"truncated":false,"stdoutTail":null,"stderrTail":null})
    );
    for bad in [
        "project.test()",
        r#"project.test(targets:["../outside.test.ts"])"#,
        r#"project.test(targets:["missing.test.ts"])"#,
        r#"project.test(targets:["a.js"])"#,
        r#"project.test(targets:["*.test.ts"])"#,
    ] {
        assert_eq!(run_project(bad, false)["phase"], "execute");
    }
    assert!(!ws.0.join("launched").exists());
    ws.write("-leading π.test.ts", "test");
    let result = run_project(r#"project.test(targets:["-leading π.test.ts"])"#, true);
    assert_eq!(
        result,
        json!({"status":"passed","passed":2,"failed":0,"run":{"exitCode":0,"timedOut":false,"complete":true},"recognized":true,"failures":[],"withheld":false,"truncated":false,"stdoutTail":null,"stderrTail":null})
    );
    assert_eq!(
        fs::read_to_string(ws.0.join("launched")).unwrap(),
        format!("fixed\n{}\n", ws.0.join("-leading π.test.ts").display())
    );
    assert_eq!(
        invoke(&["eval", "project.test()"], "", false)["phase"],
        "authorize"
    );
}

#[cfg(unix)]
#[test]
fn project_requires_positive_evidence_and_timeout_overrides_counts() {
    let ws = Workspace::new();
    for (script, status) in [
        ("echo done", "unknown"),
        (r#"echo '{"passed":1,"failed":0}'"#, "passed"),
        (r#"echo '{"passed":1,"failed":1}'"#, "failed"),
        (r#"echo '{"passed":1,"failed":0}'; exit 3"#, "failed"),
        (
            "echo '# pass 1'; echo '# fail 0'; exec /bin/sleep 2",
            "timeout",
        ),
    ] {
        let program = fixture(&ws, script);
        // macOS can spend seconds checking a new executable on its first
        // launch. Pay that cost before the run that has a time limit.
        if status != "timeout" {
            Command::new(&program).output().unwrap();
        }
        let result = run(&[
            "eval",
            "project.test(timeoutMs: 5000)",
            "--test-program",
            &program,
            "--project-root",
            ws.path(),
            "--timeout-ms",
            if status == "timeout" { "100" } else { "5000" },
        ]);
        assert_eq!(result["status"], status);
    }
}

#[test]
fn literal_counts_keep_line_boundaries_and_retract_late_sensitive_hits() {
    let ws = Workspace::new();
    let data = format!("{}{}{}", "ok\r\n".repeat(16383), "π🙂marker\n", "marker");
    ws.write("data", data.as_bytes());
    let args = [
        "eval",
        r#"repo.search("marker").count()"#,
        "--root",
        ws.path(),
    ];
    assert_eq!(run(&args), 2);
    ws.write("data", format!("{}\npassword=synthetic\n", data));
    invoke(&args, "", false);
    let preview = run(&["eval", r#"repo.search("marker")"#, "--root", ws.path()]);
    assert_eq!(preview["total"], 0);
    assert_eq!(preview["sensitiveSkipped"], 1);
}

#[test]
fn ask_limits_effects_results_and_diagnostics() {
    let ws = Workspace::new();
    let args = [
        "ask",
        "examples/oversized.jlt",
        "--root",
        ws.path(),
        "--allow",
        "repo.files",
    ];
    assert_eq!(run(&args), false);
    fs::File::create(ws.0.join("unlabeled-file"))
        .unwrap()
        .set_len(10485761)
        .unwrap();
    assert_eq!(run(&args), true);
    let fixed = json!({"phase":"ask","error":"no answer"});
    assert_eq!(invoke(&args[..4], "", false), fixed);
    ws.write(".env", "marker");
    for src in [
        "return true",
        "permissions {}\nreturn \"arbitrary text\"",
        "permissions { repo.read }\nreturn repo.read(\"hidden\").text == \"x\"",
        "permissions { repo.search }\nreturn repo.search(\"marker\").count() > 0",
        "permissions { out.create }\nreturn out.create(\"side-effect\",\"text\") == \"side-effect\"",
        "permissions { tool.run }\nreturn tool.run().exitCode == 0",
        "permissions {}\nif true { throw IOError(\"arbitrary text\") }\nreturn false"
    ] {
        assert_eq!(invoke(&["ask","-","--root",ws.path(),"--allow","repo.read,repo.search,out.create,tool.run"],src,false),fixed);
    }
    assert!(!ws.0.join("side-effect").exists());
}

#[test]
fn schema_describes_bounded_and_compact_array_results() {
    let src = r#"task report() {
        let rows: int[] = []
        let i = 0
        while i < 1100 { rows.push(i)
            i += 1 }
        return rows
    }"#;
    let value = invoke(&["run", "-"], src, true);
    assert_eq!(value["total"], 1100);
    assert_eq!(value["truncated"], true);
    let schema = invoke(&["schema", "-"], src, true);
    let variants = schema["outputSchema"]["oneOf"].as_array().unwrap();
    assert_eq!(variants[0]["type"], "array");
    assert_eq!(variants[1]["properties"]["truncated"]["const"], true);
    assert_eq!(
        variants[1]["properties"]["items"]["items"]["type"],
        "integer"
    );
    let compact = invoke(&["schema", "-", "--compact"], src, true);
    assert_eq!(
        compact["outputSchema"]["oneOf"][2]["properties"]["columns"]["type"],
        "array"
    );
    assert_eq!(
        invoke(&["schema", "-", "--exact"], src, true)["outputSchema"]["type"],
        "array"
    );
    assert_eq!(
        invoke(
            &["run", "-", "--exact", "--args", r#"{"n":2}"#],
            "task collect(n: int) { return [n, n] }",
            true
        ),
        json!([2, 2])
    );
    assert_eq!(
        invoke(&["run", "-", "--exact"], src, false)["phase"],
        "output"
    );
}

#[test]
fn schemas_include_only_reachable_types_and_separate_handles_from_inputs() {
    let src = r#"permissions { repo.read }
    type Choice = First(name: string) | Second(index: int)
    type Request = { items: Choice[], threshold: int = 3, note: string? = null }
    task consume(data: Request, path: string = "data") needs source: ReadDir {
        let file = try source.read(path)
        return data
    }"#;
    let schema = invoke(
        &[
            "schema",
            "-",
            "--require-permissions",
            "--allow",
            "repo.read",
        ],
        src,
        true,
    );
    assert_eq!(
        schema["sourceHash"],
        invoke(&["inspect", "-"], src, true)["sourceHash"]
    );
    assert_eq!(schema["requiredPermissions"], json!(["repo.read"]));
    let input = &schema["inputSchema"];
    assert_eq!(input["required"], json!(["data"]));
    assert_eq!(input["properties"]["path"]["default"], "data");
    assert!(input["properties"].get("source").is_none());
    assert_eq!(input["$defs"]["Request"]["required"], json!(["items"]));
    assert_eq!(
        input["$defs"]["Choice"]["oneOf"][0]["properties"]["kind"]["const"],
        "First"
    );
    assert_eq!(input["$defs"].as_object().unwrap().len(), 2);
    assert_eq!(
        schema["outputSchema"]["$defs"]["Request"]["required"],
        json!(["items", "note", "threshold"])
    );
    assert_eq!(
        invoke(&["schema", "-", "--allow", "none"], src, false)["phase"],
        "authorize"
    );
    let recursive = "type Node = { children: Node[] }\ntask tree(n: Node) { return n }";
    assert_eq!(
        invoke(&["schema", "-"], recursive, true)["inputSchema"]["$defs"]["Node"]["properties"]
            ["children"]["items"]["$ref"],
        "#/$defs/Node"
    );
}

#[test]
fn node_runs_a_leading_dash_test_filename_when_available() {
    let binary = if cfg!(windows) { "node.exe" } else { "node" };
    let Some(node) = std::env::var_os("NODE").map(PathBuf::from).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|folder| folder.join(binary))
            .find(|file| file.is_absolute() && file.is_file())
    }) else {
        return;
    };
    let ws = Workspace::new();
    ws.write(
        "-example test.test.cjs",
        "require('node:test')('sample', () => {})",
    );
    let result = run(&[
        "eval",
        r#"project.test(targets: ["-example test.test.cjs"])"#,
        "--test-program",
        node.to_str().unwrap(),
        "--project-root",
        ws.path(),
        "--test-files",
        "**/*.test.cjs",
        "--test-args",
        r#"["--test","--test-reporter=tap"]"#,
    ]);
    assert_eq!(result["status"], "passed", "{result}");
}

#[test]
fn runnable_examples_have_exact_headers_and_matching_schemas() {
    for entry in fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|name| name.to_str()) != Some("jlt") {
            continue;
        }
        let file = path.file_name().unwrap().to_str().unwrap();
        let relative = format!("examples/{file}");
        let check = |cmd| {
            let mut args = vec![cmd, relative.as_str(), "--require-permissions"];
            if matches!(file, "issues.jlt" | "related.jlt" | "lookup.jlt") {
                args.extend(["--module", "modules/issues.json"]);
            } else if file == "handoff.jlt" {
                args.extend(["--module", "modules/release.json"]);
            }
            run(&args)
        };
        let report = check("inspect");
        let schema = check("schema");
        assert_eq!(
            report["permissions"]["declared"], schema["requiredPermissions"],
            "{file}"
        );
        assert_eq!(report["sourceHash"], schema["sourceHash"], "{file}");
    }
}

#[cfg(unix)]
#[test]
fn only_named_host_variables_reach_the_approved_child() {
    let ws = Workspace::new();
    let program = fixture(&ws, r#"printf '%s|%s' "$JLT_ONE" "$JLT_TWO""#);
    let exec = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args(["eval", "tool.run().stdout", "--tool", &program])
            .args(extra)
            .env("JLT_ONE", "one")
            .env("JLT_TWO", "two")
            .output()
            .unwrap()
    };
    for (extra, want) in [
        (vec![], "|"),
        (vec!["--tool-env", "JLT_ONE"], "one|"),
        (vec!["--test-env", "JLT_ONE"], "|"),
    ] {
        let out = exec(&extra);
        assert!(out.status.success());
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), want);
    }
    for bad in [
        "JLT_ONE,JLT_ONE",
        "JLT_ONE=other",
        "*",
        "JLT_ONE,",
        "9abc",
        "JLT_MISSING_12345",
    ] {
        let out = exec(&["--tool-env", bad]);
        assert!(!out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stderr).unwrap()["phase"],
            "authorize"
        );
    }
}

#[cfg(unix)]
#[test]
fn incomplete_tool_streams_are_withheld() {
    let ws = Workspace::new();
    let tool = fixture(
        &ws,
        r#"echo "other stream" >&2
printf '%140000s' marker"#,
    );
    let result = run(&["eval", "tool.run()", "--tool", &tool]);
    assert_eq!(
        result,
        json!({"exitCode":0,"timedOut":false,"complete":false,"stdoutOmittedBytes":140000,"stderrOmittedBytes":13})
    );
}

#[cfg(unix)]
#[test]
fn invalid_unicode_cli_input_never_panics_or_echoes_raw_data() {
    use std::os::unix::ffi::OsStringExt;
    let output = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .arg("ask")
        .arg(std::ffi::OsString::from_vec(vec![0xff]))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        json!({"phase":"ask","error":"no answer"})
    );
}

#[test]
fn duplicate_json_keys_are_rejected_before_projection_or_effects() {
    let ws = Workspace::new();
    let src = r#"type Item = { n: int }
    task save(x: Item) needs out: WriteDir {
        return try out.writeJson("result.json", x.n)
    }"#;
    for data in [
        r#"{"x":{"n":1},"x":{"n":2}}"#,
        r#"{"x":{"n":1,"\u006e":2}}"#,
    ] {
        let err = invoke(
            &["run", "-", "--args", data, "--write-root", ws.path()],
            src,
            false,
        );
        assert_eq!(err["phase"], "arguments");
        assert!(err["error"]
            .as_str()
            .unwrap()
            .contains("duplicate JSON key"));
        assert!(!ws.0.join("result.json").exists());
    }
    ws.write("data.json", r#"[{"n":0},{"n":null,"n":1}]"#);
    for ty in ["Item[]", "Json"] {
        let src = format!("type Item = {{ n: int }}\nreturn repo.json<{ty}>(\"data.json\")");
        let err = invoke(&["run", "-", "--root", ws.path()], &src, false);
        assert!(err["error"]
            .as_str()
            .unwrap()
            .contains("duplicate JSON key"));
    }
    ws.write("package.json", r#"{"scripts":{},"scripts":{}}"#);
    assert_eq!(
        invoke(&["eval", "repo.projects()", "--root", ws.path()], "", false)["phase"],
        "execute"
    );
}

#[cfg(unix)]
#[test]
fn conflicting_runner_counts_never_establish_success() {
    let ws = Workspace::new();
    let program = fixture(&ws, r#"echo '{"passed":4,"failed":2,"failed":0}'"#);
    let result = run(&[
        "eval",
        "project.test()",
        "--test-program",
        &program,
        "--project-root",
        ws.path(),
    ]);
    assert_eq!(result["status"], "unknown");
}

#[test]
fn native_and_interpreted_arithmetic_reject_nonfinite_intermediates() {
    for (expr, arg) in [("1.0 / x", "0"), ("x * x", "1e200")] {
        for header in ["function f(x: float64): float64", "task f(x: float64)"] {
            let src = format!("{header} {{ let bad = {expr}\n return 1.0 / bad }}");
            let args = format!(r#"{{"x":{arg}}}"#);
            assert_eq!(
                invoke(&["run", "-", "--args", &args], &src, false)["phase"],
                "execute"
            );
        }
    }
    let src = "task f(xs: float64[]) { return [v for v in xs if 1.0 / v > 0.0].sum() }";
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"xs":[0]}"#], src, false)["phase"],
        "execute"
    );
}

#[test]
fn native_loops_and_fused_reductions_share_the_host_budget() {
    let src = "function two(xs: float64[]): float64 {
        let total = 0.0
        for x in xs { total += x }
        if total > 0.0 { for v in xs { total += v } }
        return total
    }";
    let run = |source, args, steps, ok| {
        invoke(
            &["run", "-", "--args", args, "--max-steps", steps],
            source,
            ok,
        )
    };
    let args = r#"{"xs":[1,2]}"#;
    assert_eq!(run(src, args, "3", false)["phase"], "execute");
    assert_eq!(run(src, args, "4", true), 6.0);
    assert_eq!(run(src, r#"{"xs":[-1,-2]}"#, "2", true), -3.0);
    let mixed = format!(
        "{src}\ntask f(xs: float64[]) {{
        let first = two(xs)
        return first + [v * v for v in xs].sum()
    }}"
    );
    assert_eq!(run(&mixed, args, "5", false)["phase"], "execute");
    assert_eq!(run(&mixed, args, "6", true), 11.0);
    invoke(&["eval", "1", "--max-steps", "0"], "", false);
}

#[test]
fn concurrent_reports_have_one_winner_and_no_staging_residue() {
    let out = Workspace::new();
    let args = [
        "eval",
        r#"out.writeJson("report.json", 42)"#,
        "--write-root",
        out.path(),
    ];
    let writers: Vec<_> = (0..5)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_jialat"))
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut winners = 0;
    for mut writer in writers {
        match writer.wait().unwrap().code() {
            Some(0) => winners += 1,
            Some(1) => (),
            other => panic!("unexpected exit {other:?}"),
        }
    }
    assert_eq!(winners, 1);
    assert_eq!(fs::read_to_string(out.0.join("report.json")).unwrap(), "42");
    assert_eq!(fs::read_dir(&out.0).unwrap().count(), 1);
    out.write(".jialat-stage-1234", "partial");
    invoke(
        &[
            "eval",
            r#"repo.read(".jialat-stage-1234")"#,
            "--root",
            out.path(),
        ],
        "",
        false,
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(out.0.join("report.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }
}

#[test]
fn text_expansion_and_diagnostics_fail_with_bounded_errors() {
    let small = "a".repeat(4097);
    let src = format!(r#"text.length(text.replace("{small}", "a", "{small}"))"#);
    let failure = invoke(&["eval", "-"], &src, false);
    assert_eq!(failure["phase"], "execute");
    assert!(failure["error"].as_str().unwrap().contains("16 MiB"));
    let error = invoke(&[&"x".repeat(5000)], "", false);
    assert_eq!(error["error"], "diagnostic exceeds 4096 bytes");
    assert_eq!(run(&["eval", r#"text.replace("a猫", "", "-")"#]), "-a-猫-");
    assert_eq!(run(&["eval", r#"text.join(["","b",""], "|")"#]), "|b|");
}

#[test]
fn waits_observe_creation_and_have_independent_permissions() {
    let ws = Workspace::new();
    let args = [
        "ask",
        "examples/ready.jlt",
        "--allow",
        "repo.waitText",
        "--root",
        ws.path(),
        "--args",
        r#"{"path":"job/result.log","marker":"finished"}"#,
        "--wait-ms",
        "3000",
    ];
    let path = ws.0.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        fs::create_dir_all(path.join("job")).unwrap();
        fs::write(path.join("job/result.log"), "finished\n").unwrap();
    });
    assert_eq!(run(&args), true);
    writer.join().unwrap();
    let mut denied = args;
    denied[3] = "repo.waitFile";
    assert_eq!(invoke(&denied, "", false)["phase"], "ask");
    let check = |expr: &str, ok| {
        invoke(
            &[
                "eval",
                expr,
                "--root",
                ws.path(),
                "--allow",
                "repo.waitFile",
                "--wait-ms",
                "5",
            ],
            "",
            ok,
        )
    };
    assert_eq!(
        check(r#"repo.waitFile("job/result.log", minBytes: 1)"#, true),
        true
    );
    assert_eq!(
        check(r#"repo.waitFile("job/result.log", minBytes: 500)"#, true),
        false
    );
    assert_eq!(check(r#"repo.waitFile("missing")"#, true), false);
    for bad in [
        r#"repo.waitFile("job")"#,
        r#"repo.waitFile("../outside")"#,
        r#"repo.waitFile(".env")"#,
        r#"repo.waitFile("missing", minBytes: -1)"#,
        r#"repo.waitText("job/result.log", "finished")"#,
    ] {
        check(bad, false);
    }
}

#[test]
fn waiting_checks_the_entire_snapshot_before_answering() {
    let ws = Workspace::new();
    ws.write("job.log", "done\npassword=synthetic-value\n");
    ws.write("bad.log", [255u8]);
    ws.write("big.log", vec![b'x'; 4 * 1024 * 1024 + 1]);
    let args = [
        "eval",
        r#"repo.waitText("job.log", "done")"#,
        "--root",
        ws.path(),
        "--wait-ms",
        "1",
    ];
    assert_eq!(invoke(&args, "", false)["phase"], "privacy");
    for name in ["bad.log", "big.log", ".env"] {
        let expr = format!(r#"repo.waitText("{name}", "done")"#);
        let mut other = args;
        other[1] = &expr;
        invoke(&other, "", false);
    }
    ws.write("job.log", "pending");
    assert_eq!(run(&args), false);
    for timeout in ["0", "600001"] {
        let mut bad = args;
        bad[5] = timeout;
        assert_eq!(invoke(&bad, "", false)["phase"], "authorize");
    }
}

#[test]
fn wait_command_distinguishes_readiness_timeout_and_denial_without_content() {
    let ws = Workspace::new();
    ws.write("job log", "READY\n");
    ws.write("private", "READY\npassword=synthetic-value");
    let check = |args: &[&str], code: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_jialat"))
            .env("PATH", "")
            .args(["wait"])
            .args(args)
            .args(["--root", ws.path(), "--wait-ms", "2"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code));
        assert!(out.stdout.is_empty());
        if code == 1 {
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stderr).unwrap(),
                json!({"phase":"wait","error":"no answer"})
            );
        } else {
            assert!(out.stderr.is_empty())
        }
    };
    check(&["job log"], 0);
    check(
        &["job log", "--contains", "READY", "--allow", "repo.waitText"],
        0,
    );
    check(
        &["job log", "--min-bytes", "1", "--allow", "repo.waitFile"],
        0,
    );
    check(&["job log", "--min-bytes", "99"], 2);
    check(&["missing"], 2);
    check(&["job log", "--contains", "missing"], 2);
    check(
        &["job log", "--contains", "READY", "--allow", "repo.waitFile"],
        1,
    );
    check(&["job log", "--contains", "READY", "--min-bytes", "1"], 1);
    check(&["private", "--contains", "READY"], 1);
    check(&["job log", "--tool", "anything"], 1);
    check(&[".env"], 1);
    check(&["job log", "--allow", "none"], 1);
    check(&["job log", "--root", "."], 1);
    invoke(&["wait", "job log"], "", false);
    invoke(&["eval", "true", "--contains", "READY"], "", false);
}

#[test]
fn log_cursor_round_trip_across_processes_preserves_boundaries() {
    let ws = Workspace::new();
    ws.write("job.log", "π\r\n\nworking");
    let page = |cursor: &str, finished: bool, ok| {
        let expr = format!(r#"repo.log("job.log",after:"{cursor}",limit:1,finished:{finished})"#);
        invoke(
            &["eval", &expr, "--allow", "repo.log", "--root", ws.path()],
            "",
            ok,
        )
    };
    let a = page("", false, true);
    assert_eq!(a["lines"], json!([{"line":1,"text":"π"}]));
    assert_eq!(a["more"], true);
    assert_eq!(a["pending"], true);
    let b = page(a["next"].as_str().unwrap(), false, true);
    assert_eq!(b["lines"], json!([{"line":2,"text":""}]));
    assert_eq!(b["more"], false);
    let next = b["next"].as_str().unwrap();
    let idle = page(next, false, true);
    assert_eq!(idle["lines"], json!([]));
    assert_eq!(idle["next"], next);
    assert_eq!(idle["pending"], true);
    let append = |bytes: &[u8]| {
        fs::OpenOptions::new()
            .append(true)
            .open(ws.0.join("job.log"))
            .unwrap()
            .write_all(bytes)
            .unwrap()
    };
    append(b" still\ndone");
    let c = page(next, false, true);
    assert_eq!(c["lines"], json!([{"line":3,"text":"working still"}]));
    let d = page(c["next"].as_str().unwrap(), true, true);
    assert_eq!(d["lines"], json!([{"line":4,"text":"done"}]));
    assert_eq!(d["pending"], false);
    append(b" appended");
    assert_eq!(
        page(d["next"].as_str().unwrap(), true, false)["phase"],
        "execute"
    );
}

#[test]
fn cursors_reject_changes_rotation_other_roots_and_sensitive_suffixes() {
    let ws = Workspace::new();
    let other = Workspace::new();
    let content = "start\nsecond\n";
    ws.write("job.log", content);
    other.write("job.log", content);
    ws.write("alias.log", content);
    let get = |dir: &Workspace, path: &str, after: &str, ok| {
        let args = json!({"path":path,"after":after}).to_string();
        invoke(
            &[
                "examples/log.jlt",
                "--root",
                dir.path(),
                "--allow",
                "repo.log",
                "--require-permissions",
                "--args",
                &args,
            ],
            "",
            ok,
        )
    };
    let a = get(&ws, "job.log", "", true);
    let cursor = a["next"].as_str().unwrap();
    get(&other, "job.log", cursor, false);
    get(&ws, "alias.log", cursor, false);
    get(&ws, "job.log", "invalid", false);
    fs::rename(ws.0.join("job.log"), ws.0.join("rotated.log")).unwrap();
    ws.write("job.log", content);
    get(&ws, "job.log", cursor, false);
    let b = get(&ws, "job.log", "", true);
    let next = b["next"].as_str().unwrap();
    ws.write("job.log", "START\nsecond\n");
    get(&ws, "job.log", next, false);
    ws.write("job.log", "short");
    get(&ws, "job.log", next, false);
    ws.write("job.log", "start\nsecond\npassword=synthetic");
    assert_eq!(get(&ws, "job.log", next, false)["phase"], "privacy");
    let expr = r#"repo.log("job.log",limit:1).lines"#;
    assert_eq!(
        invoke(&["eval", expr, "--root", ws.path()], "", false)["phase"],
        "privacy"
    );
    assert_eq!(
        invoke(
            &["eval", expr, "--root", ws.path(), "--allow", "repo.read"],
            "",
            false
        )["phase"],
        "authorize"
    );
}

#[test]
fn log_pages_bound_encoded_bytes_and_refuse_invalid_input() {
    let ws = Workspace::new();
    let eval = |expr: &str, ok| invoke(&["eval", expr, "--root", ws.path()], "", ok);
    let line = format!("{}\n", "\t".repeat(1100));
    ws.write("out", line.repeat(2));
    let first = eval(r#"repo.log("out")"#, true);
    assert_eq!(first["lines"].as_array().unwrap().len(), 1);
    assert_eq!(first["more"], true);
    let second = eval(
        &format!(r#"repo.log("out", after:{})"#, first["next"]),
        true,
    );
    assert_eq!(second["lines"][0]["text"], line.trim_end_matches('\n'));
    assert_eq!(second["more"], false);
    for bad in [
        r#"repo.log("out",limit:0)"#,
        r#"repo.log("../out")"#,
        r#"repo.log(".env")"#,
        r#"repo.log("out",limit:101)"#,
    ] {
        eval(bad, false);
    }
    for bytes in [vec![0], vec![255], vec![b'x'; 5000]] {
        ws.write("out", bytes);
        eval(r#"repo.log("out",finished:true)"#, false);
    }
}

#[test]
fn overloaded_toolkit_names_resolve_defaults_from_declared_receiver() {
    let src = r#"task check() needs git: ReadDir, repo: Git {
        let changes = try repo.log(1)
        let recent = try git.log("build.log", finished: true)
        return recent.lines.count() + changes.count()
    }"#;
    let info = invoke(&["inspect", "-"], src, true);
    assert_eq!(
        info["permissions"]["required"],
        json!(["git.log", "repo.log"])
    );
}

#[test]
fn failures_skip_noise_and_resume_at_each_matching_record() {
    let ws = Workspace::new();
    let messages = [
        "error[E0001]: build broke",
        "FAIL tests/main.ts",
        "not ok 4 - dependency",
        "thread 'test' panicked at main.rs:5",
        "Traceback (most recent call last):",
        "TypeError: missing argument",
        "src/main.ts(7,5): error: invalid type",
        "\x1b[31mERROR\x1b[0m: example",
        "--- FAIL: TestEntry (0.01s)",
        "test report ... FAILED",
    ];
    ws.write(
        "job.log",
        messages
            .iter()
            .map(|msg| format!("0 errors\n{msg}\n"))
            .collect::<String>()
            + "done\n",
    );
    let mut cursor = String::new();
    for (i, msg) in messages.iter().enumerate() {
        let expr = format!(r#"repo.failures("job.log",after:"{cursor}",limit:1)"#);
        let page = run(&[
            "eval",
            &expr,
            "--root",
            ws.path(),
            "--allow",
            "repo.failures",
        ]);
        assert_eq!(page["lines"], json!([{"line":2*i+2,"text":msg}]));
        assert_eq!(page["more"], i + 1 < messages.len());
        cursor = page["next"].as_str().unwrap().to_string();
    }
    let expr = format!(r#"repo.log("job.log",after:"{cursor}")"#);
    assert_eq!(
        invoke(&["eval", &expr, "--root", ws.path()], "", false)["phase"],
        "execute"
    );
    let expr = r#"repo.failures("job.log")"#;
    assert_eq!(
        invoke(
            &["eval", expr, "--root", ws.path(), "--allow", "repo.log"],
            "",
            false
        )["phase"],
        "authorize"
    );
    ws.write("job.log", "error: earlier\npass\x1b[0mword=synthetic");
    assert_eq!(
        invoke(&["eval", expr, "--root", ws.path()], "", false)["phase"],
        "privacy"
    );
}

#[test]
fn build_summary_preserves_exit_status_when_diagnostics_are_absent_or_incomplete() {
    let ws = Workspace::new();
    let args = [
        "examples/build.jlt",
        "--root",
        ws.path(),
        "--wait-ms",
        "5",
        "--require-permissions",
        "--allow",
        "repo.read,repo.waitFile,repo.failures",
    ];
    assert!(invoke(&args, "", false)["error"]
        .as_str()
        .unwrap()
        .contains("timed out"));
    ws.write("job.exit", "17\n");
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
    ws.write("job.log", "an unfamiliar diagnostic");
    assert_eq!(
        run(&args),
        json!({"exitCode":17,"failures":[],"more":false,"next":""})
    );
    ws.write(
        "job.log",
        "ERROR: first\nERROR: second\nERROR: third\nERROR: fourth",
    );
    let partial = run(&args);
    assert_eq!(partial["more"], true);
    assert_eq!(partial["failures"].as_array().unwrap().len(), 3);
    assert_eq!(partial["exitCode"], 17);
    let expr = format!(
        r#"repo.failures("job.log",after:{},finished:true)"#,
        partial["next"]
    );
    let last = run(&["eval", &expr, "--root", ws.path()]);
    assert_eq!(last["lines"], json!([{"line":4,"text":"ERROR: fourth"}]));
    assert_eq!(last["more"], false);
    ws.write("job.exit", "0");
    assert_eq!(run(&args)["exitCode"], 0);
    for bad in ["-1", "256", "null", "0.1", "incomplete"] {
        ws.write("job.exit", bad);
        invoke(&args, "", false);
    }
}

// The CLI integration test executable doubles as a portable fixture, so
// process-tree cleanup is exercised even with no shell available.
#[test]
fn supervised_child_fixture() {
    if !std::path::Path::new("jialat-supervisor-fixture").is_file() {
        return;
    }
    match std::env::var("JIALAT_FIXTURE_STAGE").as_deref() {
        Ok("leader") => {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "supervised_child_fixture", "--nocapture"])
                .env("JIALAT_FIXTURE_STAGE", "worker")
                .spawn()
                .unwrap();
            child.wait().unwrap();
        }
        Ok("worker") => {
            fs::write("started", "yes").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1800));
            fs::write("late-write", "unexpected").unwrap();
        }
        _ => (),
    }
}

#[test]
fn supervised_process_tree_stops_at_timeout() {
    check_tree_limit("--timeout-ms");
}

#[test]
fn supervised_process_tree_stops_at_run_deadline() {
    check_tree_limit("--deadline-ms");
}

fn check_tree_limit(limit: &str) {
    let ws = Workspace::new();
    ws.write("jialat-supervisor-fixture", "");
    let result = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .env("PATH", "")
        .env("JIALAT_FIXTURE_STAGE", "leader")
        .args(["eval", "tool.run()", "--tool"])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--tool-args",
            r#"["--exact","supervised_child_fixture","--nocapture"]"#,
            "--tool-env",
            "JIALAT_FIXTURE_STAGE",
            "--tool-cwd",
            ws.path(),
            limit,
            "1200",
        ])
        .output()
        .unwrap();
    if limit == "--deadline-ms" {
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stderr).unwrap()["phase"],
            "limit"
        );
    } else {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let data: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(data["timedOut"], true);
        assert!(data.get("stdout").is_none());
    }
    assert!(ws.0.join("started").exists());
    std::thread::sleep(std::time::Duration::from_millis(850));
    assert!(!ws.0.join("late-write").exists());
}

#[test]
fn run_limits_cannot_be_caught_or_reset_by_helpers() {
    let ws = Workspace::new();
    let src = r#"function exists(dir: ReadDir): bool throws IOError {
        return try dir.exists("job")
    }
    let first = exists(repo)
    return exists(repo) catch error => true"#;
    let call = |count, ok| {
        invoke(
            &["run", "-", "--root", ws.path(), "--max-calls", count],
            src,
            ok,
        )
    };
    assert_eq!(call("2", true), false);
    assert!(call("1", false)["error"]
        .as_str()
        .unwrap()
        .contains("toolkit call budget"));
    assert_eq!(
        run(&[
            "eval",
            r#"text.length("abc")"#,
            "--max-calls",
            "0",
            "--max-processes",
            "0"
        ]),
        3
    );
    let launch = |count, ok| {
        invoke(
            &[
                "run",
                "-",
                "--tool",
                env!("CARGO_BIN_EXE_jialat"),
                "--tool-args",
                r#"["--version"]"#,
                "--max-processes",
                count,
            ],
            r#"let first = tool.run()
        return tool.run() catch err => first"#,
            ok,
        )
    };
    assert_eq!(launch("2", true)["exitCode"], 0);
    for limit in ["0", "1"] {
        assert!(launch(limit, false)["error"]
            .as_str()
            .unwrap()
            .contains("external process budget"));
    }
}

#[test]
fn watchdog_covers_blocked_stdin_and_discloses_nothing_in_ask() {
    use std::time::{Duration, Instant};
    let mut child = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .args(["ask", "-", "--allow", "none", "--deadline-ms", "100"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _open_stdin = child.stdin.take().unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("watchdog did not stop a blocked read");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stderr).unwrap(),
        json!({"phase":"ask","error":"no answer"})
    );
}

#[test]
fn deadline_preempts_retries_and_prevents_later_writes() {
    let ws = Workspace::new();
    let result = invoke(
        &[
            "run",
            "-",
            "--root",
            ws.path(),
            "--write-root",
            ws.path(),
            "--wait-ms",
            "2000",
            "--deadline-ms",
            "100",
        ],
        r#"let ready = repo.waitFile("missing") catch err => false
        return out.writeJson("late.json",ready)"#,
        false,
    );
    assert_eq!(result["phase"], "limit");
    assert!(!ws.0.join("late.json").exists());
    for invalid in ["0", "86400001", "-1"] {
        invoke(&["eval", "1", "--deadline-ms", invalid], "", false);
    }
    assert_eq!(run(&["eval", "1", "--deadline-ms", "5000"]), 1);
}

#[test]
fn memory_budget_rejects_invalid_thresholds() {
    for invalid in ["0", "-1", "1.5", "18446744073709551615"] {
        assert_eq!(
            invoke(&["eval", "1", "--max-memory-mib", invalid], "", false)["error"],
            "invalid --max-memory-mib"
        );
    }
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn memory_budget_stops_nested_allocations_before_later_effects() {
    let out = Workspace::new();
    let src = format!(
        r#"let block = "{}"
let items = [{}]
let row = [block for i in items]
let page = [row for i in items]
let pages = [page for i in items]
out.create("later.txt", "ok")
return pages.count()"#,
        "a".repeat(2048),
        ["1"; 32].join(",")
    );
    let args = |limit| {
        [
            "run",
            "-",
            "--write-root",
            out.path(),
            "--allow-create",
            "--max-memory-mib",
            limit,
            "--deadline-ms",
            "10000",
        ]
    };
    assert_eq!(
        invoke(&args("32"), &src, false),
        json!({"phase":"limit","error":"run memory limit exceeded"})
    );
    assert!(!out.0.join("later.txt").exists());
    assert_eq!(invoke(&args("256"), &src, true), 32);
    assert_eq!(fs::read(out.0.join("later.txt")).unwrap(), b"ok");
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn memory_budget_preserves_restricted_errors() {
    for cmd in ["ask", "wait"] {
        assert_eq!(
            invoke(&[cmd, "absent", "--max-memory-mib", "1"], "", false),
            json!({"phase":cmd,"error":"no answer"})
        );
    }
    assert_eq!(run(&["eval", "6 * 7", "--max-memory-mib", "256"]), 42);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn unsupported_memory_monitoring_fails_closed() {
    assert_eq!(
        invoke(&["eval", "1", "--max-memory-mib", "64"], "", false),
        json!({"phase":"limit","error":"peak memory unavailable"})
    );
}

#[test]
fn experimental_methods_are_visible_in_discovery() {
    let tools = run(&["tools"]);
    for owner in ["cron", "remote"] {
        for entry in tools[owner].as_object().unwrap().values() {
            assert!(entry.as_str().unwrap().contains("experimental"));
        }
    }
    assert!(tools["os"]["cpuTemperature"]
        .as_str()
        .unwrap()
        .contains("experimental"));
    assert!(!tools["os"]["disk"]
        .as_str()
        .unwrap()
        .contains("experimental"));
}

#[test]
fn agent_diagnostics_explain_type_errors_before_effects() {
    let ws = Workspace::new();
    let src = r#"out.create("later", "must not run")
let value = [1].get(5)
if true {
    let n: int = value
}
return true"#;
    for args in [
        vec!["inspect", "-"],
        vec!["run", "-", "--write-root", ws.path(), "--allow-create"],
    ] {
        let error = invoke(&args, src, false);
        assert_eq!(error["phase"], "check");
        assert_eq!(error["code"], "TYPE_MISMATCH");
        assert_eq!(error["line"], 4);
        assert_eq!(error["expected"], "int");
        assert_eq!(error["actual"], "int?");
        assert!(error["suggestion"].as_str().unwrap().contains("??"));
    }
    assert!(!ws.0.join("later").exists());
    let err = invoke(&["inspect", "-"], "let amount = 1\nreturn amuont", false);
    assert_eq!(err["code"], "UNKNOWN_BINDING");
    assert_eq!(err["line"], 2);
    assert!(err["suggestion"].as_str().unwrap().contains("amount"));
    let err = invoke(&["inspect", "-"], "let x = 1\nreturn (", false);
    assert_eq!(err["code"], "SYNTAX_ERROR");
    assert_eq!(err["line"], 2);
    let err = invoke(
        &["ask", "-", "--allow", "none"],
        "let a: int = true\nreturn false",
        false,
    );
    assert_eq!(err, json!({"phase":"ask","error":"no answer"}));
}

#[test]
fn agent_diagnostics_bound_expanded_types_before_effects() {
    use std::fmt::Write as _;
    let ws = Workspace::new();
    for (levels, wide) in [(70, false), (13, true)] {
        let mut src = String::from("out.create(\"later\", \"untouched\")\nlet v0 = 0\n");
        for i in 0..levels {
            let rhs = if wide {
                format!("{{left:v{i},right:v{i}}}")
            } else {
                format!("[v{i}]")
            };
            writeln!(src, "let v{} = {rhs}", i + 1).unwrap();
        }
        src.push_str("return true");
        let error = invoke(
            &[
                "run",
                "-",
                "--write-root",
                ws.path(),
                "--allow-create",
                "--deadline-ms",
                "5000",
            ],
            &src,
            false,
        );
        assert_eq!(error["phase"], "check");
        assert_eq!(error["code"], "TYPE_LIMIT");
        assert!(!ws.0.join("later").exists());
    }
}

#[cfg(unix)]
#[test]
fn proposal_checks_approval_and_withdrawal_without_touching_the_checkout() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let Some(client) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("git"))
        .find(|p| p.is_absolute() && p.is_file())
    else {
        return;
    };
    let ws = Workspace::new();
    let git = |args: &[&str]| {
        let result = Command::new(&client)
            .current_dir(&ws.0)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    git(&["init", "-q"]);
    let name = "src/-π file";
    ws.write(name, "first\r\nπold!\r\n");
    fs::set_permissions(ws.0.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    ws.write("other", "original");
    ws.write(".env", "harmless");
    ws.write("private", "hello\npassword=synthetic");
    ws.write("ambiguous", "aaa");
    ws.write("label", "passXsynthetic");
    ws.write("demo.py", "password = 'before'\n");
    ws.write("binary", b"hello\0");
    symlink("other", ws.0.join("link")).unwrap();
    git(&["add", "-f", "."]);
    git(&["commit", "-qm", "base"]);
    ws.write("other", "staged");
    git(&["add", "other"]);
    ws.write(name, "local changes");
    ws.write("demo.py", "password = 'worktree'\n");
    let before = git(&["status", "--porcelain"]);
    let base = git(&["rev-parse", "HEAD"]);
    let evaluate = |expr: &str, flags: &[&str], ok: bool| {
        let mut args = vec![
            "eval",
            expr,
            "--git-root",
            ws.path(),
            "--git-client",
            client.to_str().unwrap(),
        ];
        args.extend_from_slice(flags);
        invoke(&args, "", ok)
    };
    let preview = r#"git.plan("src/-π file","old","new")"#;
    let edit = r#"git.propose("src/-π file","old","new")"#;
    assert_eq!(evaluate(preview, &[], false)["phase"], "authorize");
    assert_eq!(
        evaluate(edit, &["--allow", "git.propose"], false)["phase"],
        "authorize"
    );
    for (path, old, new) in [
        ("link", "other", "x"),
        ("../other", "original", "x"),
        ("binary", "hello", "x"),
        ("ambiguous", "aa", "x"),
        ("private", "hello", "x"),
        (".env", "harmless", "x"),
        ("label", "X", "word="),
    ] {
        let expr = format!("git.plan({path:?},{old:?},{new:?})");
        let failure = evaluate(&expr, &["--allow", "git.plan"], false);
        assert!(!failure.to_string().contains("synthetic"));
        if matches!(path, "private" | ".env" | "label") {
            assert_eq!(failure["phase"], "privacy");
        }
    }
    let plan = evaluate(preview, &["--allow", "git.plan"], true);
    assert_eq!(plan["line"], 2);
    assert_eq!(plan["column"], 2);
    let id = plan["id"].as_str().unwrap();
    let flags = ["--allow", "git.propose", "--approve-edit", id];
    evaluate(&edit.replace("new", "changed"), &flags, false);
    assert!(git(&["for-each-ref", "refs/jialat"]).is_empty());
    let reference = format!("refs/jialat/edits/{id}");
    // Race two real CLI processes with the same authorization. The loser
    // cannot update the winner's proposal, even with the same input.
    let launch = || {
        Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args([
                "eval",
                edit,
                "--git-root",
                ws.path(),
                "--git-client",
                client.to_str().unwrap(),
            ])
            .args(flags)
            .env("PATH", "")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut attempts = [launch(), launch()].map(|p| p.wait_with_output().unwrap());
    attempts.sort_by_key(|r| !r.status.success());
    assert!(attempts[0].status.success());
    assert_eq!(attempts[1].status.code(), Some(1));
    assert!(attempts[1].stdout.is_empty());
    assert!(String::from_utf8_lossy(&attempts[1].stderr).contains("could not publish proposal"));
    let proposal: Value = serde_json::from_slice(&attempts[0].stdout).unwrap();
    let commit = proposal["commit"].as_str().unwrap();
    assert_eq!(git(&["rev-parse", &reference]).trim(), commit);
    assert_eq!(
        git(&["show", &format!("{commit}:{name}")]),
        "first\r\nπnew!\r\n"
    );
    assert!(git(&["ls-tree", commit, "--", name]).starts_with("100755 blob"));
    assert_eq!(git(&["show", &format!("{commit}:other")]), "original");
    assert_eq!(git(&["rev-parse", "HEAD"]), base);
    assert_eq!(git(&["status", "--porcelain"]), before);
    assert_eq!(git(&["show", ":other"]), "staged");
    assert_eq!(fs::read(ws.0.join(name)).unwrap(), b"local changes");
    let withdraw = |p: &Value, ok| {
        evaluate(
            "git.withdraw()",
            &[
                "--allow",
                "git.withdraw",
                "--withdraw-edit",
                p["receipt"].as_str().unwrap(),
            ],
            ok,
        )
    };
    withdraw(
        &json!({"receipt":format!("{id}:{}", "0".repeat(40))}),
        false,
    );
    assert_eq!(withdraw(&proposal, true), id);
    let second = evaluate(edit, &flags, true);
    assert_ne!(proposal, second);
    withdraw(&proposal, false);
    assert_eq!(git(&["rev-parse", &reference]).trim(), second["commit"]);
    withdraw(&second, true);
    let diff = evaluate(r#"git.diff("demo.py")"#, &["--allow", "git.diff"], true);
    assert!(diff["text"]
        .as_str()
        .unwrap()
        .contains("password = 'worktree'"));
    let source_edit = r#"git.plan("demo.py","password = 'before'","password = 'after'")"#;
    let plan = evaluate(source_edit, &["--allow", "git.plan"], true);
    assert_eq!(
        evaluate(
            source_edit,
            &["--allow", "git.plan", "--strict-privacy"],
            false
        )["phase"],
        "privacy"
    );
    let proposal = evaluate(
        &source_edit.replace("git.plan", "git.propose"),
        &[
            "--allow",
            "git.propose",
            "--approve-edit",
            plan["id"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(
        git(&[
            "show",
            &format!("{}:demo.py", proposal["commit"].as_str().unwrap())
        ]),
        "password = 'after'\n"
    );
    withdraw(&proposal, true);
    assert_eq!(git(&["status", "--porcelain"]), before);
    let joined = r#"git.plan("demo.py","before","pass" + "word=assembled")"#;
    assert_eq!(
        evaluate(joined, &["--allow", "git.plan"], false)["phase"],
        "privacy"
    );
    // Several edits form one commit. Their order does not affect approval.
    let change = |path: &str, old: &str, new: &str| {
        format!("FileEdit {{ path: {path:?}, old: {old:?}, replacement: {new:?} }}")
    };
    let several = |op: &str, also: &[String]| {
        format!(
            r#"git.{op}("src/-π file","first","1st",also:[{}])"#,
            also.join(",")
        )
    };
    let also = [
        change("other", "original", "changed"),
        change(name, "old", "new"),
    ];
    let swapped = [also[1].clone(), also[0].clone()];
    // A no-op in one file invalidates the entire batch, even when another
    // file would change. Both matches are unique and do not overlap.
    let cancelled = [
        change("other", "orig", "origi"),
        change("other", "inal", "nal"),
    ];
    let refused = evaluate(
        &several("plan", &cancelled),
        &["--allow", "git.plan"],
        false,
    );
    assert!(refused["error"].as_str().unwrap().contains("unchanged"));
    assert!(git(&["for-each-ref", "refs/jialat"]).is_empty());
    let plan = evaluate(&several("plan", &also), &["--allow", "git.plan"], true);
    assert_eq!(plan["also"].as_array().unwrap().len(), 2);
    let flags = [
        "--allow",
        "git.propose",
        "--approve-edit",
        plan["id"].as_str().unwrap(),
    ];
    evaluate(&several("propose", &also[..1]), &flags, false);
    let both = evaluate(&several("propose", &swapped), &flags, true);
    let commit = both["commit"].as_str().unwrap();
    assert_eq!(
        git(&["show", &format!("{commit}:{name}")]),
        "1st\r\nπnew!\r\n"
    );
    assert_eq!(git(&["show", &format!("{commit}:other")]), "changed");
    assert!(git(&["ls-tree", commit, "--", name]).starts_with("100755 blob"));
    assert_eq!(
        git(&["diff", "--name-only", "HEAD", commit])
            .lines()
            .count(),
        2
    );
    assert_eq!(git(&["status", "--porcelain"]), before);
    withdraw(&both, true);
    // One unusable edit refuses the whole proposal.
    for (bad, reason) in [
        (change("ambiguous", "aa", "x"), "ambiguous"),
        (change("missing", "a", "x"), "cannot edit missing"),
        (change(name, "irst", "x"), "overlap"),
        (change("private", "hello", "x"), "privacy"),
        (change("label", "X", "word="), "privacy"),
    ] {
        let failure = evaluate(&several("plan", &[bad]), &["--allow", "git.plan"], false);
        assert!(failure.to_string().contains(reason), "{failure}");
        assert!(!failure.to_string().contains("synthetic"));
    }
    assert!(git(&["for-each-ref", "refs/jialat"]).is_empty());
    git(&["commit", "-qm", "advance"]);
    // Retry the identical approved batch so only HEAD invalidates it.
    evaluate(&several("propose", &also), &flags, false);
    assert!(git(&["for-each-ref", "refs/jialat"]).is_empty());
}

#[cfg(unix)]
#[path = "cli/verify.rs"]
mod verify;

#[test]
fn apply_and_undo_only_move_the_approved_isolated_branch() {
    let Some(client) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join(if cfg!(windows) { "git.exe" } else { "git" }))
        .find(|p| p.is_absolute() && p.is_file())
    else {
        return;
    };
    let ws = Workspace::new();
    let git = |args: &[&str]| {
        let output = Command::new(&client)
            .current_dir(&ws.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.autocrlf=false",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q"]);
    ws.write("a.txt", "before\n");
    git(&["add", "a.txt"]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    let call = |source: &str, extra: &[&str], ok| {
        let mut args = vec![
            "eval",
            source,
            "--git-root",
            ws.path(),
            "--git-client",
            client.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        invoke(&args, "", ok)
    };
    let plan = call(
        r#"git.plan("a.txt","before","after")"#,
        &["--allow", "git.plan"],
        true,
    );
    let propose = || {
        call(
            r#"git.propose("a.txt","before","after")"#,
            &[
                "--allow",
                "git.propose",
                "--approve-edit",
                plan["id"].as_str().unwrap(),
            ],
            true,
        )
    };
    let proposed = propose();
    let apply = |proposal: &Value, ok| {
        call(
            "git.apply()",
            &[
                "--allow",
                "git.apply",
                "--apply-edit",
                proposal["receipt"].as_str().unwrap(),
            ],
            ok,
        )
    };
    assert_eq!(
        call("git.apply()", &["--allow", "git.apply"], false)["phase"],
        "authorize"
    );
    ws.write("a.txt", "dirty\n");
    let applied = apply(&proposed, true);
    let branch = applied["branch"].as_str().unwrap();
    assert!(branch.starts_with("jialat/"));
    let reference = format!("refs/heads/{branch}");
    assert_eq!(git(&["show", &format!("{reference}:a.txt")]), "after");
    assert_eq!(git(&["rev-parse", "HEAD"]), base);
    assert_eq!(fs::read(ws.0.join("a.txt")).unwrap(), b"dirty\n");
    apply(&proposed, false);
    let undo = |ok| {
        call(
            "git.undo()",
            &[
                "--allow",
                "git.undo",
                "--undo-edit",
                applied["receipt"].as_str().unwrap(),
            ],
            ok,
        )
    };
    git(&["update-ref", &reference, &base]);
    undo(false);
    assert_eq!(git(&["rev-parse", &reference]), base);
    git(&[
        "update-ref",
        &reference,
        proposed["commit"].as_str().unwrap(),
    ]);
    let linked = Workspace::new();
    git(&["worktree", "add", "-q", linked.path(), branch]);
    undo(false);
    git(&["worktree", "remove", linked.path()]);
    assert_eq!(undo(true), branch);
    undo(false);
    assert!(git(&["for-each-ref", &reference]).is_empty());
    let stale = propose();
    git(&["commit", "--allow-empty", "-qm", "advance"]);
    apply(&stale, false);
    assert!(git(&["for-each-ref", "refs/heads/jialat"]).is_empty());
}

#[path = "cli/interop.rs"]
mod interop;
#[path = "cli/mcp.rs"]
mod mcp;

#[path = "cli/privacy.rs"]
mod privacy;

#[path = "cli/capture.rs"]
mod capture;

#[path = "cli/choices.rs"]
mod choices;

#[path = "cli/narrowing.rs"]
mod narrowing;

#[path = "cli/maps.rs"]
mod maps;

#[path = "cli/arrays.rs"]
mod arrays;

#[path = "cli/strings.rs"]
mod strings;

#[path = "cli/growth.rs"]
mod growth;

#[path = "cli/search.rs"]
mod search;

#[path = "cli/control.rs"]
mod control;
#[path = "cli/preview.rs"]
mod preview;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[path = "cli/server.rs"]
mod server;
#[cfg(any(unix, windows))]
#[path = "cli/workflow.rs"]
mod workflow;

#[test]
fn log_views_only_remove_lf_and_crlf_and_resume_after_original_bytes() {
    let ws = Workspace::new();
    let first = "error: π  \r\n";
    let second = "error: two\r\r\n";
    let last = "error: partial\r";
    ws.write("mixed.log", format!("{first}{second}{last}"));
    for op in ["log", "failures"] {
        let page = |after: &str, finished: bool| {
            let expr =
                format!(r#"repo.{op}("mixed.log",after:"{after}",limit:1,finished:{finished})"#);
            run(&[
                "eval",
                &expr,
                "--root",
                ws.path(),
                "--allow",
                &format!("repo.{op}"),
            ])
        };
        let a = page("", false);
        assert_eq!(a["lines"], json!([{"line":1,"text":"error: π  "}]));
        let next = a["next"].as_str().unwrap();
        assert!(next.starts_with(&format!("v1:{}:", first.len())));
        let b = page(next, false);
        assert_eq!(b["lines"], json!([{"line":2,"text":"error: two\r"}]));
        assert_eq!(b["pending"], true);
        let next = b["next"].as_str().unwrap();
        assert!(next.starts_with(&format!("v1:{}:", first.len() + second.len())));
        let c = page(next, true);
        assert_eq!(c["lines"], json!([{"line":3,"text":last}]));
        assert_eq!(c["pending"], false);
    }
}
