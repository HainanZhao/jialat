use super::{invoke, run, Workspace};
use serde_json::json;

#[test]
fn record_fields_can_use_wire_keys_that_are_keywords() {
    let src = r#"type Job = { task:string, type:string, return:int }
        task report(rows:Job[]) {
            let first = rows.get(0)
            return { task:first?.task, type:rows[0].type, return:rows[0].return }
        }"#;
    let data = r#"{"rows":[{"task":"build","type":"test","return":0}]}"#;
    assert_eq!(
        invoke(&["run", "-", "--args", data], src, true),
        json!({"task":"build","type":"test","return":0})
    );
    for invalid in [
        "let task = 1\nreturn task",
        "return { task }",
        "type task = { x:int }\nreturn 1",
    ] {
        assert_eq!(invoke(&["run", "-"], invalid, false)["phase"], "parse");
    }
}

#[test]
fn typed_callbacks_chain_capture_and_sort_stably() {
    let src = r#"type Row = { team:string, ms:int, ok:bool }
        task slow(rows: Row[], threshold: int) {
            let selected = rows.filter(row => row.ok and row.ms > threshold)
            let ranked = selected.sortBy(x => x.team).sortBy(x => x.ms, descending: true)
            return ranked.map(x => x.team)
        }"#;
    let args = r#"{"threshold":10,"rows":[{"team":"b","ms":21,"ok":true},{"team":"a","ms":21,"ok":true},{"team":"slow","ms":30,"ok":true},{"team":"skip","ms":11,"ok":false},{"team":"fast","ms":10,"ok":true}]}"#;
    assert_eq!(
        invoke(&["run", "-", "--args", args], src, true),
        json!(["slow", "a", "b"])
    );
    assert_eq!(
        invoke(
            &["run", "-", "--args", r#"{"threshold":1,"rows":[]}"#],
            src,
            true
        ),
        json!([])
    );
    for bad in [
        src.replace("row.ok and ", "row.name and "),
        src.replace("row.ok and row.ms > threshold", "row.ms"),
        src.replace("x => x.ms", "x => x"),
        src.replace("descending: true", "descending: 1"),
    ] {
        assert_eq!(invoke(&["inspect", "-"], &bad, false)["phase"], "check");
    }
    assert_eq!(
        run(&["eval", r#"["d","a","b"].sortBy(s => s)"#]),
        json!(["a", "b", "d"])
    );
    assert_eq!(
        run(&["eval", "[3, 1, 2].sortBy(n => n, descending: false)"]),
        json!([1, 2, 3])
    );
}

#[test]
fn callback_grants_are_checked_even_for_empty_arrays_and_keys_cost_one_step() {
    let ws = Workspace::new();
    let source = r#"let xs: string[] = []
        return xs.map(path => repo.read(path).text)"#;
    let check = invoke(&["inspect", "-"], source, true);
    assert_eq!(check["permissions"]["required"], json!(["repo.read"]));
    invoke(&["run", "-", "--allow", "none"], source, false);
    assert_eq!(
        invoke(&["run", "-", "--root", ws.path()], source, true),
        json!([])
    );
    let sort = "return [3,2,1].sortBy(n => n)";
    invoke(&["run", "-", "--max-steps", "2"], sort, false);
    assert_eq!(
        invoke(&["run", "-", "--max-steps", "3"], sort, true),
        json!([1, 2, 3])
    );
}

#[test]
fn checked_reductions_handle_empty_arrays_and_large_integers() {
    let fields = "return {sum:xs.sum(), min:xs.min(), max:xs.max()}";
    for ty in ["int", "float64"] {
        let src = format!("task stats(xs: {ty}[]) {{ {fields} }}");
        let result = invoke(&["run", "-", "--args", r#"{"xs":[]}"#], &src, true);
        assert_eq!(result["sum"].as_f64(), Some(0.0));
        assert!(result["min"].is_null() && result["max"].is_null());
    }
    assert_eq!(
        run(&["eval", "[1,-4,10000000000000001].max()"]),
        json!(10000000000000001i64)
    );
    assert_eq!(run(&["eval", "[1.1,-4.5,2.0].min()"]), json!(-4.5));
    assert_eq!(
        run(&["eval", "[3,4,5].filter(x => x != 4).map(x => x * x).sum()"]),
        34
    );
    assert_eq!(
        invoke(&["eval", "[9223372036854775807,1,-1].sum()"], "", false)["phase"],
        "execute"
    );
    for bad in ["[true].min()", r#"["x"].max()"#, "[false].sum()"] {
        assert_eq!(invoke(&["eval", bad], "", false)["phase"], "check");
    }
}

#[test]
fn fused_projection_does_not_hide_earlier_overflow_behind_budget() {
    for expr in [
        "return [x * x for x in xs].sum()",
        "let ys = [x * x for x in xs]\nreturn ys.sum()",
    ] {
        let source = format!("task stats(xs:float64[]) {{ {expr} }}");
        let error = invoke(
            &[
                "run",
                "-",
                "--args",
                r#"{"xs":[1e308,1.0]}"#,
                "--max-steps",
                "1",
            ],
            &source,
            false,
        );
        assert!(
            error["error"].as_str().unwrap().contains("non-finite"),
            "{error}"
        );
    }
}

#[test]
fn sort_keys_evaluate_once_and_preserve_equal_key_order() {
    let ws = Workspace::new();
    let source = r#"let items = ["c","a","b"]
        return items.sortBy(path => out.create(path,"ok"))"#;
    let sorted = invoke(
        &[
            "run",
            "-",
            "--write-root",
            ws.path(),
            "--allow-create",
            "--max-calls",
            "3",
        ],
        source,
        true,
    );
    assert_eq!(sorted, json!(["a", "b", "c"]));
    for name in ["c", "a", "b"] {
        assert_eq!(std::fs::read(ws.0.join(name)).unwrap(), b"ok");
    }
    assert_eq!(
        run(&["eval", r#"["c","b","a"].sortBy(v => 1,descending:true)"#]),
        json!(["c", "b", "a"])
    );
}

#[test]
fn empty_float_reduction_and_precision_are_distinct_from_integers() {
    let source = "task values(xs: float64[]) { return xs.map(v => v * v).sum() }";
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"xs":[]}"#], source, true),
        json!(0.0)
    );
    assert_eq!(
        invoke(
            &["run", "-", "--args", r#"{"xs":[1.0,2.0,3.0]}"#],
            source,
            true
        ),
        json!(14.0)
    );
    let source = "task values(xs: int[]) { return xs.filter(v => v > 0).sum() }";
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"xs":[]}"#], source, true),
        json!(0)
    );
    assert_eq!(
        run(&[
            "eval",
            "[10000000000000001,10000000000000000].sortBy(n => n)"
        ]),
        json!([10000000000000000i64, 10000000000000001i64])
    );
}

#[test]
fn skip_preserves_order_types_and_the_original_input() {
    let source = "task page(xs: int[], n: int) { return {page:xs.skip(n).take(2), all:xs} }";
    for (n, expected) in [
        (0, json!([3, 2])),
        (1, json!([2, 1])),
        (3, json!([])),
        (i64::MAX, json!([])),
    ] {
        let args = json!({"xs":[3,2,1],"n":n}).to_string();
        assert_eq!(
            invoke(&["run", "-", "--args", &args], source, true),
            json!({"page":expected,"all":[3,2,1]})
        );
    }
    assert_eq!(run(&["eval", "[1.0,2.0].skip(1).sum()"]), json!(2.0));
    let rows = r#"type Row = { name: string, ok: bool }
        task select(rows: Row[]) { return rows.skip(1).take(1).map(r => r.name) }"#;
    let args =
        r#"{"rows":[{"name":"a","ok":true},{"name":"b","ok":false},{"name":"c","ok":true}]}"#;
    assert_eq!(
        invoke(&["run", "-", "--args", args], rows, true),
        json!(["b"])
    );
    let ws = Workspace::new();
    ws.write("lines.rs", "keep a\nignore\nkeep b\nkeep c\n");
    let filtered =
        r#"repo.read("lines.rs").text.lines().filter(s => s.startsWith("keep")).skip(1).take(1)"#;
    assert_eq!(
        run(&["eval", filtered, "--root", ws.path()]),
        json!(["keep b"])
    );
    assert_eq!(
        invoke(&["eval", "[1].skip(-1)"], "", false)["phase"],
        "execute"
    );
    for expr in ["[1].skip(true)", "(1).skip(2)", "[1].skip(1.0)"] {
        assert_eq!(invoke(&["eval", expr], "", false)["phase"], "check");
    }
}

#[test]
fn take_is_an_explicit_prefix_and_preserves_the_source() {
    let source = "task top(xs: int[], n: int) { return {first:xs.take(n), all:xs} }";
    for (n, expected) in [(0, json!([])), (1, json!([3])), (9, json!([3, 2]))] {
        let args = json!({"xs":[3,2],"n":n}).to_string();
        let got = invoke(&["run", "-", "--args", &args], source, true);
        assert_eq!(got, json!({"first":expected,"all":[3,2]}));
    }
    assert_eq!(
        invoke(&["eval", "[1].take(-1)"], "", false)["phase"],
        "execute"
    );
    for expr in ["[1].take(true)", "(1).take(2)", "[1].take(1.0)"] {
        assert_eq!(invoke(&["eval", expr], "", false)["phase"], "check");
    }
    assert_eq!(run(&["eval", "[1.0,2.0].take(1).sum()"]), json!(1.0));
}

#[test]
fn projection_fields_are_inferred_and_checked_before_sorting() {
    let source =
        "let rows = [2,3].map(n => {n, square:n*n})\nreturn rows.sortBy(r => r.square).take(1)";
    assert_eq!(
        invoke(&["run", "-"], source, true),
        json!([{"n":2,"square":4}])
    );
    for invalid in [
        source.replace("r.square", "r.squared"),
        source.replace("square:", "n:"),
    ] {
        assert_eq!(invoke(&["inspect", "-"], &invalid, false)["phase"], "check");
    }
}

#[test]
fn interpolated_reductions_keep_their_own_numeric_types() {
    for (expression, answer) in [
        (r#""{[1].sum()} {[1.5].sum()}""#, "1 1.5"),
        (r#""{[1.5].sum()} {[1].sum()}""#, "1.5 1"),
    ] {
        assert_eq!(run(&["eval", expression]), answer);
    }
}

#[test]
fn loops_accept_any_array_expression_and_evaluate_it_once() {
    for (source, expected) in [
        ("for s in \"a,b\".split(\",\") { acc = acc + s }", "ab"),
        ("for n in [1, 2].map(x => x * 2) { acc = acc + \"{n}\" }", "24"),
        ("for a in [\"x\", \"y\"] {\nfor b in [\"1\", \"2\"] {\nif b == \"2\" { continue }\nacc = acc + a + b }\n}", "x1y1"),
        // Changing an input inside the body does not change the iteration.
        ("let xs = [1, 2]\nfor x in xs.take(2) {\nxs = [9]\nacc = acc + \"{x}\" }", "12"),
    ] {
        let src = format!("let acc = \"\"\n{source}\nreturn acc");
        assert_eq!(invoke(&["run", "-"], &src, true), expected, "{source}");
    }
    for (source, message) in [
        (
            "for x in 3 { break }",
            "expected a materialized array, got int",
        ),
        ("for x in xs { break }", "unknown binding 'xs'"),
    ] {
        let err = invoke(&["inspect", "-"], &format!("{source}\nreturn 1"), false);
        assert!(err["error"].as_str().unwrap().contains(message), "{err}");
    }
    let ws = Workspace::new();
    ws.write("a.txt", "x\ny");
    // A fallible source still needs `try` in a named task.
    let task = r#"task t() needs repo: ReadDir {
        let n = 0
        for l in try repo.read("a.txt").text.lines() { n += 1 }
        return n
    }"#;
    assert_eq!(invoke(&["run", "-", "--root", ws.path()], task, true), 2);
    let err = invoke(&["inspect", "-"], &task.replace("try ", ""), false);
    assert_eq!(err["phase"], "check");
}

#[test]
fn optional_arguments_can_be_positional() {
    let ws = Workspace::new();
    ws.write("a.ts", "TODO TODO");
    ws.write("a.js", "TODO");
    for call in [
        r#"repo.search("TODO", "*.ts").count()"#,
        r#"repo.search("TODO", inFiles: "*.ts").count()"#,
        r#"repo.search("TODO", "*.ts", regex: true).count()"#,
    ] {
        assert_eq!(run(&["eval", call, "--root", ws.path()]), 2, "{call}");
    }
    for (call, phase) in [
        (r#"repo.search("TODO", 1)"#, "check"),
        (r#"repo.search("TODO", inFiles: "*.ts", true)"#, "parse"),
        (r#"repo.search("TODO", "*.ts", false, 1)"#, "check"),
    ] {
        let err = invoke(&["eval", call, "--root", ws.path()], "", false);
        assert_eq!(err["phase"], phase, "{call}");
    }
}

#[test]
fn discovery_describes_every_record_a_signature_uses() {
    let run_type = run(&["tools", "tool.run"])["types"]["Run"].clone();
    for field in [
        "complete: bool",
        "exitCode: int",
        "stderr: string",
        "timedOut: bool",
    ] {
        assert!(run_type.as_str().unwrap().contains(field), "{run_type}");
    }
    let log = run(&["tools", "repo.log"]);
    assert_eq!(log["types"].as_object().unwrap().len(), 2);
    assert_eq!(log["types"]["LogLine"], "{ line: int, text: string }");
    let tests = run(&["tools", "project.test"]);
    assert!(tests["types"]["Outcome"]
        .as_str()
        .unwrap()
        .contains("\"passed\""));
    let issues = run(&["tools", "--module", "modules/issues.json"]);
    assert!(issues["types"]["Issue"]
        .as_str()
        .unwrap()
        .contains("title: string"));
    assert!(run(&["tools", "text"]).get("types").is_none());
    let two = run(&["tools", "tool.run,repo.log"]);
    assert!(two["tool"]["run"].is_string() && two["types"]["LogPage"].is_string());
    let err = invoke(&["tools", "repo.log,repo.erase"], "", false);
    assert!(err["error"].as_str().unwrap().contains("'repo.erase'"));
    // No signature or field may mention a record that is left undescribed.
    for handle in [
        "repo", "out", "git", "tool", "project", "os", "remote", "cron", "json",
    ] {
        let listed = run(&["tools", handle]);
        let mut text = String::new();
        for group in listed.as_object().unwrap().values() {
            for line in group.as_object().unwrap().values() {
                // Quoted text is a permitted value, not a type name.
                text.extend(line.as_str().unwrap().split('"').step_by(2));
                text.push(' ');
            }
        }
        for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            if word.starts_with(|c: char| c.is_ascii_uppercase())
                && !matches!(word, "T" | "Json" | "Hit" | "Map")
            {
                assert!(listed["types"][word].is_string(), "{handle}: {word}");
            }
        }
    }
}

#[test]
fn inspect_identifies_interpreted_and_conditional_loops() {
    let source = "task count(xs:int[]) {
        let total = 0
        for x in xs { total += x }
        for x in xs { if x == 0 { break } }
        while total < 0 { total += 1 }
        return total
    }";
    let report = invoke(&["inspect", "-"], source, true);
    assert_eq!(
        report["loops"],
        serde_json::json!([
            {"function":"count","line":3,"mode":"adaptive"},
            {"function":"count","line":4,"mode":"interpreted"},
            {"function":"count","line":5,"mode":"specialized"}
        ])
    );
}

#[test]
fn inspect_reports_only_reachable_loop_modes() {
    let src = r#"function unused(xs: string[]): int {
        for x in xs { break }
        return 1
    }
    function squares(xs:float64[]):float64 {
        let total = 0.0
        for x in xs { total += x*x }
        return total
    }
    task count(xs:string[], numbers:float64[]) {
        let total = 0
        for x in xs { if x.contains("ERROR") { total += 1 } }
        return {total, sum:squares(numbers)}
    }"#;
    let report = invoke(&["inspect", "-"], src, true);
    assert_eq!(
        report["loops"],
        json!([
            {"function":"squares","line":7,"mode":"jit"},
            {"function":"count","line":12,"mode":"specialized"}
        ])
    );
}
