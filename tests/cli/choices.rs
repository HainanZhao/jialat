use super::{invoke, Workspace};
use serde_json::json;

#[test]
fn closed_toolkit_values_reject_typos_before_effects() {
    let ws = Workspace::new();
    let source = r#"let p = out.create("side-effect", "ran")
        let t = project.test(targets: [])
        return t.status == "pased""#;
    let error = invoke(
        &["run", "-", "--write-root", ws.path(), "--allow-create"],
        source,
        false,
    );
    assert_eq!(error["phase"], "check");
    assert!(error["error"].as_str().unwrap().contains("passed"));
    assert!(!ws.0.join("side-effect").exists());
    for (ty, field, bad, good) in [
        ("Tests", "status", "pased", "passed"),
        ("Manifest", "adapter", "pypi", "python"),
        ("Error", "code", "IOErr", "IOError"),
        ("Temperature", "source", "sensor", "file"),
        ("Change", "index", "z", "M"),
        ("Change", "worktree", "modified", ""),
    ] {
        for (lit, ok) in [(bad, false), (good, true)] {
            let src = format!("function ok(t: {ty}): bool {{ return \"{lit}\" != t.{field} }}");
            let v = invoke(&["inspect", "-"], &src, ok);
            if !ok {
                assert_eq!(v["phase"], "check");
            }
        }
    }
}

#[test]
fn closed_literals_validate_schema_arguments_defaults_and_decoding() {
    let source = r#"type Mode = "fast" | "exact"
        type Options = { mode: Mode = "fast" }
        function choose(m: Mode): Mode {
            if m == "fast" { return "exact" }
            return "fast"
        }
        task calc(mode: Mode = "fast") {
            let opts = Options {mode}
            let values: Mode[] = ["exact",choose(opts.mode)]
            return values
        }"#;
    assert_eq!(
        invoke(&["run", "-"], source, true),
        json!(["exact", "exact"])
    );
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"mode":"exact"}"#], source, true),
        json!(["exact", "fast"])
    );
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"mode":"typo"}"#], source, false)["phase"],
        "arguments"
    );
    let schema = invoke(&["schema", "-"], source, true);
    for side in ["inputSchema", "outputSchema"] {
        assert_eq!(
            schema[side]["$defs"]["Mode"]["enum"],
            json!(["exact", "fast"])
        );
    }
    for bad in [
        source.replace("Mode = \"fast\" }", "Mode = \"typo\" }"),
        source.replace("return \"exact\"", "return \"typo\""),
        source.replace("choose(opts.mode)", "choose(\"typo\")"),
        source.replace("[\"exact\",", "[\"typo\","),
        source.replace("Mode = \"fast\" | \"exact\"", "Mode = \"fast\" | \"fast\""),
        source.replace("Options {mode}", "Options {mode:\"typo\"}"),
        source.replace("m == \"fast\"", "m == \"fa\" + \"st\""),
    ] {
        invoke(&["inspect", "-"], &bad, false);
    }
    let ws = Workspace::new();
    ws.write("items.json", r#"[{"mode":"fast"},{"mode":"typo"}]"#);
    let e = invoke(
        &["run", "-", "--root", ws.path()],
        r#"type Mode = "fast" | "exact"
        type Row = { mode: Mode }
        return repo.json<Row[]>("items.json")"#,
        false,
    );
    assert!(e["error"].as_str().unwrap().contains("$[1].mode"));
}

#[test]
fn literal_matches_are_exhaustive_and_separate_from_variants() {
    let source = r#"type Mode = "fast" | "exact"
        task calc(mode: Mode) {
            return match mode { "fast" => 1, "exact" => 2 }
        }"#;
    for (v, n) in [("fast", 1), ("exact", 2)] {
        assert_eq!(
            invoke(
                &["run", "-", "--args", &json!({"mode":v}).to_string()],
                source,
                true
            ),
            n
        );
    }
    for bad in [
        source.replace(", \"exact\" => 2", ""),
        source.replace("\"exact\" =>", "\"fast\" =>"),
        source.replace("\"fast\" =>", "\"typo\" =>"),
        source.replace("\"fast\" =>", "Fast() =>"),
        source.replace("=> 2", "=> true"),
        source.replace("Mode", "Outcome"),
    ] {
        invoke(&["inspect", "-"], &bad, false);
    }
}

#[test]
fn match_results_are_checked_against_declared_literal_type() {
    let src = r#"type Mode = "fast" | "exact"
        function toggle(mode: Mode): Mode {
          return match mode { "fast" => "exact", "exact" => "fast" }
        }"#;
    assert_eq!(
        invoke(&["run", "-", "--args", r#"{"mode":"exact"}"#], src, true),
        "fast"
    );
    invoke(
        &["inspect", "-"],
        &src.replace("=> \"fast\"", "=> \"typo\""),
        false,
    );
    let effect = r#"permissions {}
        task test(status: Outcome) {
          return match status {
            "passed" => 1
            "failed" => 2
            "skipped" => 3
            "timeout" => 4
            "unknown" => 5
          }
        }"#;
    assert_eq!(
        invoke(
            &["run", "-", "--args", r#"{"status":"unknown"}"#],
            effect,
            true
        ),
        5
    );
    assert!(invoke(
        &["inspect", "-"],
        &effect.replace("\"skipped\" => 3", ""),
        false
    )["error"]
        .as_str()
        .unwrap()
        .contains("missing case skipped"));
}
