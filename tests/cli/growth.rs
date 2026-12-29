use super::{invoke, run, Workspace};
use serde_json::{json, Value};

fn ok(src: &str) -> Value {
    invoke(&["run", "-"], src, true)
}
fn rejected(src: &str, message: &str) {
    let err = invoke(&["inspect", "-"], src, false);
    assert_eq!(err["phase"], "check", "{src}: {err}");
    let text = err["error"].as_str().unwrap();
    assert!(text.contains(message), "{src}: {text}");
}

#[test]
fn push_appends_checked_values_and_keeps_copies_apart() {
    for (body, expected) in [
        (
            "let a: string[] = []\nfor s in [\"x\", \"y\"] { a.push(s) }\nreturn a",
            json!(["x", "y"]),
        ),
        (
            "let a: float64[] = []\na.push(1.5)\na.push(2.0)\nreturn { a, total: a.sum() }",
            json!({"a":[1.5,2.0],"total":3.5}),
        ),
        ("let a = [1.5]\na.push(0.5)\nreturn a.sum()", json!(2.0)),
        (
            "let a: string?[] = []\na.push(null)\na.push(\"x\")\nreturn a",
            json!([null, "x"]),
        ),
        (
            "let a = [[1]]\na.push([2, 3])\nreturn a.map(r => r.count())",
            json!([1, 2]),
        ),
        // Arrays are values. A copy never sees a later push.
        (
            "let a = [1]\nlet b = a\na.push(2)\nreturn { a, b }",
            json!({"a":[1,2],"b":[1]}),
        ),
        // The loop runs over the array as it was when the loop started.
        (
            "let a = [1, 2]\nfor x in a { a.push(x * 10) }\nreturn a",
            json!([1, 2, 10, 20]),
        ),
        (
            "let a = [1]\nif true { a.push(a.count() + 1) }\nreturn a",
            json!([1, 2]),
        ),
    ] {
        assert_eq!(ok(body), expected, "{body}");
    }
    let ws = Workspace::new();
    ws.write("rows.json", r#"[{"id":1,"name":"a"},{"id":2,"name":"b"}]"#);
    let rows = "type Row = { id: int, name: string }\nlet rows = repo.json<Row[]>(\"rows.json\")\nlet first = rows\nrows.push(Row { id: 3, name: \"c\" })\nreturn { ids: rows.map(r => r.id), first: first.count() }";
    assert_eq!(
        invoke(&["run", "-", "--root", ws.path()], rows, true),
        json!({"ids":[1,2,3],"first":2})
    );
    for (src, message) in [
        (
            "let a: int[] = []\na.push(\"x\")\nreturn a",
            "expected int, got string",
        ),
        (
            "let a: float64[] = []\na.push(1)\nreturn a",
            "expected float64, got int",
        ),
        (
            "let a = 1\na.push(1)\nreturn a",
            "push expects an array, got int",
        ),
        ("a.push(1)\nreturn 1", "unknown binding 'a'"),
        ("for a in [[1]] { a.push(1) }\nreturn 1", "'a' is read-only"),
        (
            "task t(a: int[]) { a.push(1)\nreturn a }",
            "'a' is read-only",
        ),
        (
            "type S = \"on\" | \"off\"\nlet a: S[] = []\na.push(\"of\")\nreturn a",
            "expected S",
        ),
    ] {
        rejected(src, message);
    }
}

#[test]
fn push_keeps_every_storage_form_correct() {
    for (ty, input, value, expected) in [
        ("int[]", "[1,2]", "3", json!([1, 2, 3])),
        ("bool[]", "[true]", "false", json!([true, false])),
        ("float64[]", "[1.5]", "2.5", json!([1.5, 2.5])),
        ("string[]", r#"["a"]"#, "\"b\"", json!(["a", "b"])),
        ("int?[]", "[1]", "null", json!([1, null])),
        ("float64?[]", "[1.5]", "null", json!([1.5, null])),
        ("float64?[]", "[]", "null", json!([null])),
    ] {
        let ws = Workspace::new();
        ws.write("a.json", input);
        let src = format!("let a = repo.json<{ty}>(\"a.json\")\nlet b = a\na.push({value})\nreturn {{ a, before: b.count(), after: a.count() }}");
        let old = expected.as_array().unwrap().len();
        assert_eq!(
            invoke(&["run", "-", "--root", ws.path()], &src, true),
            json!({"a":expected,"before":old-1,"after":old}),
            "{ty}"
        );
    }
    // A buffer started by a float must still accept null.
    let src = "let a: float64?[] = []\na.push(1.5)\na.push(null)\na.push(2.5)\nreturn a";
    assert_eq!(ok(src), json!([1.5, null, 2.5]));
}

#[test]
fn map_values_follow_key_order() {
    assert_eq!(
        ok("let m: Map<int, string> = {}\nm[10] = \"c\"\nm[2] = \"b\"\nm[-1] = \"a\"\nreturn { k: m.keys(), v: m.values() }"),
        json!({"k":[-1,2,10],"v":["a","b","c"]})
    );
    assert_eq!(
        run(&["eval", r#"{"b": 1.5, "a": 2.0}.values().sum()"#]),
        json!(3.5)
    );
    assert_eq!(
        run(&["eval", r#"{"b": 1, "a": 2}.values()"#]),
        json!([2, 1])
    );
    rejected("return [1].values()", "values() expects a map");
}

#[test]
fn return_paths_share_one_type_without_accepting_misspellings() {
    let status = |early: &str| {
        format!("task t(n: int) needs p: Project {{\nif n == 0 {{ return {early} }}\nlet r = try p.test()\nreturn {{ status: r.status, ok: r.status == \"passed\" }}\n}}")
    };
    let report = invoke(
        &["inspect", "-"],
        &status(r#"{ status: "skipped", ok: false }"#),
        true,
    );
    assert_eq!(report["returns"], "{ ok: bool, status: Outcome }");
    let args = &["run", "-", "--args", r#"{"n":0}"#, "--allow", "none"];
    // Authorization still covers the path that was not taken.
    let denied = invoke(args, &status(r#"{ status: "skipped", ok: false }"#), false);
    assert_ne!(denied["phase"], "check");
    rejected(
        &status(r#"{ status: "skiped", ok: false }"#),
        "expected Outcome, choose",
    );
    rejected(&status(r#"{ status: "skipped", ok: 1 }"#), "on every path");
    rejected(&status(r#"{ status: "skipped" }"#), "on every path");
    // An arbitrary string is not a member of the closed set.
    let dynamic = status("{ status: s, ok: false }").replace("if n", "let s = \"skipped\"\nif n");
    rejected(
        &dynamic,
        "expected Outcome, got string. Declare it as let s: Outcome = ...",
    );
    let reverse = "task t(tests: Tests) { let s = \"skipped\"\ns = tests.status\nreturn s }";
    rejected(
        reverse,
        "expected string, got Outcome. Convert it with \"{value}\"",
    );
    let converted = reverse.replace("= tests.status", "= \"{tests.status}\"");
    invoke(&["inspect", "-"], &converted, true);
    let fixed = dynamic.replace("let s =", "let s: Outcome =");
    invoke(&["inspect", "-"], &fixed, true);

    for (src, input, expected) in [
        ("task t(n: int) { if n > 0 { return { line: n } }\nreturn null }", 3, json!({"line":3})),
        ("task t(n: int) { if n > 0 { return { line: n } }\nreturn null }", 0, json!(null)),
        ("task t(n: int) { if n > 0 { return { a: n, b: null } }\nreturn { a: null, b: \"x\" } }", 1, json!({"a":1,"b":null})),
        ("task t(n: int) { if n > 0 { return null }\nif n < 0 { return 1 }\nreturn 2 }", 0, json!(2)),
    ] {
        let args = json!({ "n": input }).to_string();
        assert_eq!(invoke(&["run", "-", "--args", &args], src, true), expected, "{src}");
    }
    let nullable = "function f(n: int) { if n > 0 { return n }\nreturn null }\n";
    assert_eq!(ok(&format!("{nullable}return f(1) ?? 0")), 1);
    rejected(
        &format!("{nullable}return f(1) + 1"),
        "cannot combine int? and int",
    );
    rejected(
        "task t(n: int) { if n > 0 { return \"a\" }\nreturn 1 }",
        "on every path",
    );
    rejected(
        "task t(n: int) { if n > 0 { return 1.5 }\nreturn 1 }",
        "on every path",
    );
}

#[test]
fn scripts_can_reuse_toolkit_type_names() {
    for name in ["Hit", "Failure", "Document", "Run", "Outcome"] {
        let src = format!("type {name} = {{ id: int }}\nlet xs: {name}[] = [{name} {{ id: 1 }}]\nreturn {{ {name}: xs }}");
        assert_eq!(ok(&src), json!({ name: [{"id":1}] }), "{name}");
    }
    // The toolkit's own types are unaffected.
    let src = "type Failure = { why: string }\ntask t() needs p: Project {\nlet r = try p.test()\nreturn { theirs: r.failures.map(f => f.message), mine: Failure { why: \"x\" } }\n}";
    invoke(&["inspect", "-"], src, true);
    rejected(&src.replace("f.message", "f.why"), "Failure.why");
    // A script's own set never widens the toolkit's set of the same name.
    let own = "type Outcome = \"pased\" | \"passed\"\ntask t() needs p: Project {\nlet r = try p.test()\nreturn r.status == \"pased\"\n}";
    rejected(own, "expected Outcome, choose");
    let mixed = "type Outcome = \"pased\" | \"passed\"\ntask t() needs p: Project {\nlet r = try p.test()\nlet s: Outcome = r.status\nreturn s\n}";
    rejected(mixed, "expected MyOutcome, got Outcome");
    for src in [
        "type Json = { a: int }\nreturn 1",
        "type Hit = { a: int }\ntype Hit = { b: int }\nreturn 1",
    ] {
        assert_eq!(
            invoke(&["inspect", "-"], src, false)["phase"],
            "parse",
            "{src}"
        );
    }
}

// Loop variables may borrow text from the array or column that holds it.
#[test]
fn scalars_and_borrowed_text_keep_their_values_after_the_source_changes() {
    let src = r#"type R = { k: string, n: int, f: float64, b: bool }
let words = ["a", "é", "bb"]
let rows: R[] = [R { k: "x", n: 1, f: 1.5, b: true }, R { k: "y", n: 2, f: 2.0, b: false }]
let kept: string[] = []
let last = ""
for w in words {
  last = w
  if w != "bb" { kept.push(w) }
  words.push(w)
}
let seen: Map<string, int> = {}
let sums: float64[] = []
let flags: bool[] = []
for r in rows {
  seen[r.k] = (seen.get(r.k) ?? 0) + r.n
  sums.push(r.f + 0.5)
  flags.push(not r.b)
  last = r.k
}
let ids: Map<int, string> = {}
for w in words { ids[w.length()] = w }
let opt: string?[] = ["q", null]
let blanks = 0
for o in opt { if (o ?? "none") == "none" { blanks = blanks + 1 } }
let ints: int?[] = [1, null, 3]
let total = 0
for i in ints { total = total + (i ?? 10) }
return { words, kept, last, seen, sums, flags, ids, blanks, total, text: "{last}-{total}-{flags[0]}-{sums[1]}", neg: -total, big: 9223372036854775807, same: rows[0].k == "x" and rows[1].n == 2, sorted: words.sortBy(w => w), lens: words.map(w => w.length()) }
"#;
    let expected: Value = serde_json::from_str(
        r#"{"big":9223372036854775807,"blanks":1,"flags":[false,true],"ids":{"1":"é","2":"bb"},"kept":["a","é"],"last":"y","lens":[1,1,2,1,1,2],"neg":-14,"same":true,"seen":{"x":1,"y":2},"sorted":["a","a","bb","bb","é","é"],"sums":[2.0,2.5],"text":"y-14-false-2.5","total":14,"words":["a","é","bb","a","é","bb"]}"#,
    )
    .unwrap();
    assert_eq!(ok(src), expected);
}

#[test]
fn toolkit_type_aliases_leave_variables_and_wire_names_alone() {
    let src = r#"type Hit = { id:int }
        task example(Hit:int) {
            let row = Hit { id: Hit }
            return {Hit, row}
        }"#;
    let report = invoke(&["inspect", "-"], src, true);
    assert_eq!(report["inputs"], json!({"Hit":"int"}));
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"Hit":7}"#], src, true),
        json!({"Hit":7,"row":{"id":7}})
    );
    let src = "type Hit = { id:int }\nlet Hit = 5\nreturn {Hit}";
    assert_eq!(ok(src), json!({"Hit":5}));
}

#[test]
fn push_inspection_distinguishes_checked_projections_and_effects() {
    let src = include_str!("../../bench/loops/push.jlt");
    assert_eq!(
        invoke(&["inspect", "-"], src, true)["loops"][0]["mode"],
        "specialized"
    );
    let complex = src.replace("kept.push(x)", "kept.push(x + 1)");
    assert_eq!(
        invoke(&["inspect", "-"], &complex, true)["loops"][0]["mode"],
        "specialized"
    );
    let effect = r#"let logs: string[] = []
        for name in ["log"] { if false { logs.push(repo.read(name).text) } }
        return logs"#;
    let report = invoke(&["inspect", "-"], effect, true);
    assert_eq!(report["permissions"]["required"], json!(["repo.read"]));
    invoke(&["run", "-", "--allow", "none"], effect, false);
}

#[test]
fn explain_describes_checked_permissions_and_never_quotes_the_script() {
    let explain = |source: &str, extra: &[&str]| {
        let ws = Workspace::new();
        ws.write("s.jlt", source);
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_jialat"))
            .args(["explain", &format!("{}/s.jlt", ws.path())])
            .args(extra)
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        (output.status.success(), text)
    };
    let source = "// This only reads.\nlet note = \"harmless\"\n
        out.writeJson(\"a.json\", repo.read(\"b\").text)\nreturn note";
    let (ok, text) = explain(source, &[]);
    assert!(ok);
    assert!(text.contains("READ     the contents of files in the workspace (repo.read)"));
    assert!(text.contains("CHANGE   create new JSON files in the output folder (out.writeJson)"));
    assert!(text.contains("cannot run your programs or tests or contact another system."));
    assert!(!text.contains("harmless") && !text.contains("only reads"));
    // The suggested options approve this source and nothing else.
    let options = text.lines().last().unwrap().trim();
    assert!(
        options.starts_with("--reviewed sha256:") && options.ends_with("out.writeJson,repo.read")
    );
    let (_, program) = explain("return tool.run().exitCode", &[]);
    assert!(program.contains("RUN      the one program you configure"));
    assert!(!program.contains("It cannot"));
    let (_, pure) = explain("return 1 + 1", &[]);
    assert!(pure.contains("only calculates") && pure.ends_with("--allow none\n"));
    let (_, module) = explain(
        "return issues.search(query: \"a\").count()",
        &["--module", "modules/issues.json"],
    );
    assert!(
        module.contains("CONTACT  the service 'issues' and call 'search'"),
        "{module}"
    );
    // A script that fails the check gets no summary to approve.
    let (ok, text) = explain("return repo.erase()", &[]);
    assert!(!ok && text.is_empty());
}

#[test]
fn trimmed_source_line_tests_use_the_specialized_loop() {
    let ws = Workspace::new();
    ws.write(
        "sample.py",
        "  password = 'demo'  \n\u{2003}πdata\u{2003}\n\n",
    );
    let src = r#"let lines = repo.read("sample.py").text.lines()
let selected: string[] = []
for line in lines {
    if line.trim().contains("demo") or line.trim().endsWith("data") { selected.push(line) }
}
return selected.join("|")"#;
    assert_eq!(
        invoke(&["inspect", "-"], src, true)["loops"][0]["mode"],
        "specialized"
    );
    assert_eq!(
        invoke(&["run", "-", "--root", ws.path()], src, true),
        "  password = 'demo'  |\u{2003}πdata\u{2003}"
    );
}

#[test]
fn text_filters_can_push_matching_lines() {
    let src = r#"let xs = ["error a", "ok b", "error c"]
let copy = xs
let o: string[] = []
for x in xs { if x.contains("error") { o.push(x) } }
for x in xs { if x.contains("error") { xs.push(x) } }
let maybe: string?[] = [null]
for x in xs { if x.endsWith("c") { maybe.push(x) } }
return { o, xs, copy, maybe }
"#;
    assert_eq!(
        ok(src),
        json!({
            "o":["error a","error c"],
            "xs":["error a","ok b","error c","error a","error c"],
            "copy":["error a","ok b","error c"],
            "maybe":[null,"error c","error c"]
        })
    );
    let modes = invoke(&["inspect", "-"], src, true)["loops"].clone();
    for mode in modes.as_array().unwrap() {
        assert_eq!(mode["mode"], "specialized");
    }
}

#[test]
fn column_decoding_screens_whole_objects_before_projection() {
    let row = json!({"label":"DB_PASSWORD","text":"SYNTHETIC_123_TEST"});
    let read = "type Entry = { label:string, text:string }
        task check(entries:Entry[]) { return entries[0].text }";
    let mixed = "type Entry = { n:int }
        task check(entries:Entry[], label:string, text:string) { return text }";
    let decoded = "type Entry = { label:string, text:string }
        task check(payload:string) {
            let entries = try json.decode<Entry[]>(payload)
            return entries[0].text
        }";
    for (source, args) in [
        (read, json!({"entries":[row.clone()]})),
        (
            mixed,
            json!({"entries":[{"n":1}],"label":"DB_PASSWORD","text":"SYNTHETIC_123_TEST"}),
        ),
        (decoded, json!({"payload":json!([row]).to_string()})),
    ] {
        let refusal = invoke(&["run", "-", "--args", &args.to_string()], source, false);
        assert_eq!(refusal["phase"], "privacy");
        assert!(!refusal.to_string().contains("SYNTHETIC_123_TEST"));
    }
    let benign = json!({"entries":[{"label":"service","text":"billing"}]});
    assert_eq!(
        invoke(&["run", "-", "--args", &benign.to_string()], read, true),
        "billing"
    );
}

#[test]
fn filtered_strings_keep_order_and_screen_before_counting() {
    let src = include_str!("../../bench/loops/retain.jlt");
    assert_eq!(
        invoke(&["inspect", "-"], src, true)["loops"][0]["mode"],
        "specialized"
    );
    let args = r#"{"xs":["ERROR first","ok","ERROR second"]}"#;
    let view = src.replace("kept.count()", "kept.take(1)");
    assert_eq!(
        invoke(&["run", "-", "--args", args], &view, true),
        json!(["ERROR first"])
    );
    let sensitive = r#"{"xs":["ERROR first","contact@example.com"]}"#;
    let refusal = invoke(&["run", "-", "--args", sensitive], src, false);
    assert_eq!(refusal["phase"], "privacy");
}

#[test]
fn text_slots_compose_in_a_single_loop() {
    for source in [
        include_str!("../../bench/loops/length.jlt"),
        include_str!("../../bench/loops/first.jlt"),
        include_str!("../../bench/loops/indexed.jlt"),
        include_str!("../../bench/loops/both.jlt"),
        include_str!("../../bench/loops/branch.jlt"),
        include_str!("../../bench/loops/capture.jlt"),
        include_str!("../../bench/loops/frequency.jlt"),
        include_str!("../../bench/loops/conditional.jlt"),
        include_str!("../../bench/loops/alternate.jlt"),
        include_str!("../../bench/loops/selected.jlt"),
    ] {
        assert_eq!(
            invoke(&["inspect", "-"], source, true)["loops"][0]["mode"],
            "specialized",
            "{source}"
        );
    }
}
