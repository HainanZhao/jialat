use super::{invoke, Workspace};
use serde_json::json;

#[test]
fn locals_narrow_inside_guards_and_after_early_returns() {
    for body in [
        "if v != null { return v + 1 }\nreturn 0",
        "if null == v { return 0 } else { return v + 1 }\nreturn 0",
        "if v == null { return 0 }\nreturn v + 1",
        "if v != null and v > 0 { return v + 1 }\nreturn 0",
        "if v == null or v <= 0 { return 0 }\nreturn v + 1",
        "if not (v == null) { let n = v + 1\nv = null\nreturn n }\nreturn 0",
        "if v != null { if v < 0 { v = null\nreturn 0 }\nreturn v + 1 }\nreturn 0",
    ] {
        let src = format!("function f(xs: int[]): int {{ let v = xs.get(0)\n{body} }}");
        for (args, expected) in [(r#"{"xs":[2]}"#, 3), (r#"{"xs":[]}"#, 0)] {
            assert_eq!(
                invoke(&["run", "-", "--args", args], &src, true),
                expected,
                "{body}"
            );
        }
    }
}

#[test]
fn loop_guards_refresh_each_iteration() {
    let src = r#"task sum(xs: int[]) {
        let i = 0
        let total = 0
        let v = xs.get(i)
        while v != null {
            total += v
            i += 1
            v = xs.get(i)
        }
        return total
    }"#;
    for (xs, n) in [(vec![1, 2, 3], 6), (vec![], 0)] {
        assert_eq!(
            invoke(
                &["run", "-", "--args", &json!({"xs":xs}).to_string()],
                src,
                true
            ),
            n
        );
    }
}

#[test]
fn possible_writes_kill_narrowing_before_effects() {
    let ws = Workspace::new();
    for body in [
        "if v != null { v = null\nreturn v + 1 }",
        "if v != null { if flag { v = null }\nreturn v + 1 }",
        "if v != null { for x in xs { let n = v + 1\nv = null } }",
        "if v != null { while flag { let n = v + 1\nv = null } }",
        "if v != null { for x in xs { v = null }\nreturn v + 1 }",
        "if v == null or flag { return v + 1 }",
        "if v != null { v = true }",
        "if v != null { let n = v + 1 }\nlet n = v + 1",
    ] {
        let src=format!("let marker = out.create(\"ran\", \"x\")\nlet xs = [2,3]\nlet flag = true\nlet v = xs.get(0)\n{body}\nreturn 0");
        let e = invoke(
            &["run", "-", "--write-root", ws.path(), "--allow-create"],
            &src,
            false,
        );
        assert_eq!(e["phase"], "check", "{body}");
        assert!(!ws.0.join("ran").exists());
    }
}

#[test]
fn filtered_projection_and_short_circuit_refinements_are_scoped() {
    let src = r#"task present(values: int?[]) {
        return [v + 1 for v in values if v != null and v > 0]
    }"#;
    assert_eq!(
        invoke(
            &["run", "-", "--args", r#"{"values":[null,-1,2]}"#],
            src,
            true
        ),
        json!([3])
    );
    let bad = r#"task unsafeUse(v: int?, xs: int[]) {
        let res = [v + x for x in xs if v != null]
        return v + 1
    }"#;
    assert_eq!(invoke(&["inspect", "-"], bad, false)["phase"], "check");
}
