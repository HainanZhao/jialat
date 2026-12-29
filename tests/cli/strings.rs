use super::{invoke, run, Workspace};
use serde_json::json;

#[test]
fn loop_summary_reads_spacing_and_requires_the_benchmark_verdict() {
    let ws = Workspace::new();
    let summary = include_str!("../../bench/loops/summary.jlt");
    let args = [
        "run",
        "-",
        "--require-permissions",
        "--root",
        ws.path(),
        "--allow",
        "repo.read",
        "--args",
        r#"{"path":"result.log"}"#,
    ];
    let rows = "type   items   JIALAT ms   Python ms  allocations  first ms  decode ms\n\
                lines   0   0.0  0.0  1 0.0 0.0\n\
                lines\t1000   2.0  3.0  1 0.0 0.0\n\
                both   1000  1.5  1.0  1 0.0 0.0\n";
    for (verdict, ok) in [
        ("", false),
        ("0 of 3 nonempty cases missed the speed target", false),
        ("1 of 2 nonempty cases missed the speed target", true),
    ] {
        ws.write("result.log", format!("{rows}{verdict}"));
        let result = invoke(&args, summary, ok);
        if ok {
            assert_eq!(result["cases"], 2);
            assert_eq!(result["misses"], 1);
            assert_eq!(result["closest"][0]["name"], "both");
        } else {
            assert!(result["error"].as_str().unwrap().contains("incomplete"));
        }
    }
}

#[test]
fn text_functions_work_as_methods() {
    for (method, function) in [
        (r#""a,b".split(",")"#, r#"text.split("a,b", ",")"#),
        (r#""abc".contains("b")"#, r#"text.contains("abc", "b")"#),
        (r#""abc".startsWith("b")"#, r#"text.startsWith("abc", "b")"#),
        (r#""abc".endsWith("c")"#, r#"text.endsWith("abc", "c")"#),
        (r#"" a ".trim()"#, r#"text.trim(" a ")"#),
        (
            r#""aba".replace("a", "x")"#,
            r#"text.replace("aba", "a", "x")"#,
        ),
        (r#""aé".length()"#, r#"text.length("aé")"#),
        (r#""a\nb".lines()"#, r#"text.lines("a\nb")"#),
        (r#""  a\tb ".words()"#, r#"text.words("  a\tb ")"#),
        (r#"["a", "b"].join("-")"#, r#"text.join(["a", "b"], "-")"#),
    ] {
        assert_eq!(run(&["eval", method]), run(&["eval", function]), "{method}");
    }
    for (src, expected) in [
        (r#"return " \t\r\n ".words()"#,json!([])),
        (r#"return "  π\t demo, ok\n42 ".words()"#,json!(["π","demo,","ok","42"])),
        ("let s = \" b,a \"\nreturn s.trim().split(\",\").sortBy(x => x).join(\"+\")", json!("a+b")),
        ("let xs = [\"ab\", \"c\"]\nreturn xs.filter(x => x.contains(\"b\")).map(x => x.length())", json!([2])),
        ("let xs = [\"a,b\"]\nreturn xs[0].split(\",\").count()", json!(2)),
        // `text` is an ordinary local name, and the function form still works.
        ("let text = \"a,b\"\nreturn { m: text.split(\",\"), f: text.split(text, \",\") }", json!({"m":["a","b"],"f":["a","b"]})),
        ("let s: string? = \" a\"\nif s != null { return s.trim() }\nreturn \"\"", json!("a")),
    ] {
        assert_eq!(invoke(&["run", "-"], src, true), expected, "{src}");
    }
    let ws = Workspace::new();
    ws.write("a.txt", "x\ny\n");
    let read = r#"repo.read("a.txt").text.lines().count()"#;
    assert_eq!(run(&["eval", read, "--root", ws.path()]), 2);
    // A granted tool keeps its own method of the same name.
    let lines = r#"repo.lines("a.txt", 2, 2).text.trim()"#;
    assert_eq!(run(&["eval", lines, "--root", ws.path()]), "y");
}

#[test]
fn method_mistakes_name_the_type_and_method() {
    for (src, message) in [
        ("let n = 1\nreturn n.trim()", "expected string, got int"),
        ("return [1].join(\",\")", "expected string, got int"),
        (
            "let s = \"a\"\nreturn s.split(1)",
            "expected string, got int",
        ),
        (
            "let s = \"a\"\nreturn s.split()",
            "split expects 1 argument(s), got 0",
        ),
        (
            "return \"a\".trim(\"b\")",
            "trim expects 0 argument(s), got 1",
        ),
        (
            "let s = \"a\"\nreturn s.includes(\"a\")",
            "string has no method 'includes'",
        ),
        ("return \"a\".includes(\"a\")", "unknown method 'includes'"),
        (
            "let s: string? = null\nreturn s.trim()",
            "expected string, got string?",
        ),
        ("return rep.lines(\"a\")", "missing handle 'rep'"),
    ] {
        let err = invoke(&["inspect", "-"], src, false);
        assert!(
            err["error"].as_str().unwrap().contains(message),
            "{src}: {err}"
        );
    }
}

#[test]
fn matching_lines_return_whole_lines_once_in_input_order() {
    let text = r#""skip\nERR22 and ERR44\r\nπERR99\nERR7""#;
    let pattern = r#""ERR[0-9]{{2}}""#;
    let expected = json!(["ERR22 and ERR44", "πERR99"]);
    for expr in [
        format!("{text}.matchLines({pattern})"),
        format!("text.matchLines({text},{pattern})"),
    ] {
        assert_eq!(run(&["eval", &expr]), expected);
    }
    assert_eq!(run(&["eval", r#""hello".matchLines("^none$")"#]), json!([]));
    for pattern in ["", "a*", "[", "x\ny"] {
        let expr = format!(r#""x".matchLines({})"#, json!(pattern));
        invoke(&["eval", "-"], &expr, false);
    }
    let ws = Workspace::new();
    ws.write("input.log", "ok\ncontact@example.com\n");
    let src = r#"return repo.read("input.log").text.matchLines("ok")"#;
    let err = invoke(&["run", "-", "--root", ws.path()], src, false);
    assert_eq!(err["phase"], "privacy");
    assert!(!err.to_string().contains("contact@"));
}
