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
    ws.write("src/bin.ts", b"parse(\nparse(\0");
    let args = r#"{"text":"parse("}"#;
    assert_eq!(
        run(&[
            "run",
            "examples/find.jia",
            "--args",
            args,
            "--root",
            ws.path()
        ]),
        5
    );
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
    let info = run(&["inspect", "examples/latency.jia"]);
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
            run(&["run", "examples/compute.jia", "--args", &args]),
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
        "examples/latency.jia",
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
            invoke(&["run", "examples/compute.jia", "--args", bad], "", false)["phase"],
            "arguments"
        );
    }
}

#[test]
fn stdin_arguments_and_broken_input() {
    assert_eq!(
        invoke(
            &["run", "examples/compute.jia", "--args", "-"],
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
    let info = run(&["inspect", "examples/report.jia"]);
    assert_eq!(info["defaults"]["minBytes"], 1000000);
    assert_eq!(
        info["uses"],
        json!({"logs":["files"],"reports":["writeJson"]})
    );
    let args = [
        "run",
        "examples/report.jia",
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
            "execute"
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
        "examples/health.jia",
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
    if !cfg!(target_os = "linux") {
        assert_eq!(
            run(&args[..3])["cpu"],
            json!({"available":false,"celsius":[],"source":"unavailable"})
        );
    }
}

#[test]
fn cron_preview_rejects_injection() {
    let cmd = [
        "run",
        "examples/cron.jia",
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
                "examples/cron.jia",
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
    assert_eq!(invoke(&args, src, false)["phase"], "execute");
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
        "examples/remote.jia",
        "--ssh-client",
        &client,
        "--ssh-host",
        "lab",
    ];
    assert_eq!(run(&args)["parallelism"], 8);
    ws.write("client.response", r#"{"platform":"linux"}"#);
    assert_eq!(invoke(&args, "", false)["phase"], "execute");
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
    let expr = include_str!("../bench/tasks/filter.jia");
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
    let src = include_str!("../bench/tasks/workflows/triage.jia");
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
        "return { h: repo.search(\"x\") }",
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
