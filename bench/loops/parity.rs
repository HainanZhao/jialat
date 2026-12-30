// Differential checks use the same parsed task with an unreachable break
// inserted into its body. A break forces the original statement evaluator.
use crate::{
    check,
    rows::Rows,
    runtime::{self, Data, Grants},
    syntax,
};
use serde_json::{json, Value};
use std::rc::Rc;

fn task(source: &str, input: &Value, budget: usize, table: bool) -> Result<Value, String> {
    let mut program = syntax::parse(source, false).unwrap();
    check::builtins(&mut program.records).unwrap();
    let (entry, result, contract) = check::check(&program).unwrap();
    let args = if table {
        let fields = program.records.get("Sample").unwrap();
        let rows = Rows::decode(fields, &input.to_string()).unwrap().unwrap();
        vec![Data::Table(Rc::new(rows))]
    } else {
        runtime::arguments(&program, entry, &json!({"xs":input}).to_string()).unwrap()
    };
    runtime::run(
        &program,
        &contract,
        entry,
        args,
        Grants {
            max_steps: budget,
            ..Default::default()
        },
        result,
        false,
    )
    .map_err(|err| format!("{err:#}"))
}

fn compare(source: &str, input: Value, budget: usize, table: bool) {
    let slow = source.replace("for x in xs {", "for x in xs { if false { break }\n");
    let fast = source.replace("for x in xs {", "for x in xs {\n");
    assert_ne!(slow, fast);
    let expected = task(&slow, &input, budget, table);
    let actual = task(&fast, &input, budget, table);
    assert_eq!(
        actual, expected,
        "source={source}, input={input}, budget={budget}"
    );
    if usize::BITS == 64 && !input.as_array().unwrap().is_empty() {
        let count = crate::loops::native_calls();
        crate::loops::force_native(true);
        let native = task(&fast, &input, budget, table);
        crate::loops::force_native(false);
        assert_eq!(
            crate::loops::native_calls(),
            count + 1,
            "expected native loop for {source}"
        );
        assert_eq!(
            native, expected,
            "native source={source}, input={input}, budget={budget}"
        );
    }
}

#[test]
fn generated_loops_match_reference() {
    let mut state = 7u64;
    for n in [0usize, 1, 3, 19, 67] {
        let numbers: Vec<i64> = (0..n)
            .map(|_| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                ((state >> 32) % 201) as i64 - 100
            })
            .collect();
        let flags: Vec<_> = numbers.iter().map(|&x| x > 0).collect();
        let records: Vec<_> = numbers
            .iter()
            .map(|&x| json!({"value":x,"keep":x<0}))
            .collect();
        for budget in [0, n.saturating_sub(1), n, n + 1] {
            compare(include_str!("int.jlt"), json!(numbers), budget, false);
            compare(include_str!("bool.jlt"), json!(flags), budget, false);
            compare(include_str!("record.jlt"), json!(records), budget, true);
            compare(
                "task test(xs:int[]) {
                let total = 0
                let state = true
                for x in xs {
                  let saved = total
                  state = not state
                  if (x != 0 and 9 / x >= 1) or state {
                     total = total - x
                     total = total + saved
                  } else {
                     let saved2 = -x
                     total = saved2 * 2
                  }
                }
                return {total,state}
            }",
                json!(numbers),
                budget,
                false,
            );
        }
    }
}

#[test]
fn ordered_errors_match_reference() {
    for expr in ["total + x", "total - x", "x * x", "-x", "9 / x", "x / -1"] {
        let source = format!(
            "task test(xs:int[]) {{
          let total = 1
          for x in xs {{
            if x != 3 {{ total = {expr} }}
          }}
          return total
        }}"
        );
        for first in [i64::MIN, i64::MAX, 0, 3] {
            for budget in [0, 1, 2] {
                compare(&source, json!([first, 0]), budget, false);
            }
        }
    }
}

#[test]
fn flat_columns_preserve_decoding_filtering_and_materialization() {
    let src = r#"type Sample = {name:string, keep:bool, value:int, cost:float64 = 2.5}
        task demo(xs:Sample[]) {
          let total = 0
          for x in xs { if x.keep { total += x.value } }
          return {total, first:xs.get(0), prefix:xs.take(1), names:[x.name for x in xs if x.name == "lunch" and x.keep], costs:[x.cost for x in xs if x.cost > 1.0], all:xs}
        }"#;
    for table in [false, true] {
        let data = json!([{"keep":false,"value":4,"name":"breakfast","cost":1},{"value":-5,"name":"lunch","keep":true}]);
        let expected = json!([{"name":"breakfast","keep":false,"value":4,"cost":1.0},{"name":"lunch","keep":true,"value":-5,"cost":2.5}]);
        let got = task(src, &data, 30, table).unwrap();
        assert_eq!(
            got,
            json!({"total":-5,"first":expected[0],"prefix":[expected[0]],"names":["lunch"],"costs":[2.5],"all":expected})
        );
        let empty = task(src, &json!([]), 0, table).unwrap();
        assert_eq!(
            empty,
            json!({"total":0,"first":null,"prefix":[],"names":[],"costs":[],"all":[]})
        );
    }
}

#[test]
fn primitive_buffers_survive_projections_and_aliases() {
    let src = "task test(xs:int[]) {
        let copy = xs
        return {all:xs, item:xs.get(1), total:copy.sum(), first:xs.take(2).sum(), min:copy.min(),max:xs.max()}
    }";
    assert_eq!(
        task(src, &json!([2, -3, 5]), 0, false).unwrap(),
        json!({"all":[2,-3,5],"item":-3,"total":4,"first":-1,"min":-3,"max":5})
    );
    let flags = "task test(xs:bool[]) {
        let count = 0
        for x in xs { if not x { count += 1 } }
        return {all:xs,first:xs.take(1),item:xs.get(0),count}
    }";
    assert_eq!(
        task(flags, &json!([false, true]), 2, false).unwrap(),
        json!({"all":[false,true],"first":[false],"item":false,"count":1})
    );
}

#[test]
fn float_errors_precede_later_budget_failures() {
    let kernel = include_str!("float.jlt");
    let checked = kernel.replace(
        "function squares(xs: float64[]): float64",
        "task squares(xs: float64[])",
    );
    for values in [json!([1e308, 1.0]), json!([1.0, 1e308]), json!([1.25, 2.5])] {
        for budget in 0..=2 {
            let category = |source| {
                task(source, &values, budget, false).map_err(|err| {
                    if err.contains("non-finite") {
                        "non-finite"
                    } else if err.contains("iteration budget") {
                        "budget"
                    } else {
                        panic!("unexpected diagnostic {err}")
                    }
                })
            };
            assert_eq!(
                category(kernel),
                category(&checked),
                "values={values}, steps={budget}"
            );
        }
    }
}

#[test]
fn native_cache_refreshes_columns_captures_and_remaining_budget() {
    if usize::BITS != 64 {
        return;
    }
    let source = "task test(xs:int[], start:int) {
        let total = start
        for x in xs { total += x }
        return total
    }";
    let mut program = syntax::parse(source, false).unwrap();
    check::builtins(&mut program.records).unwrap();
    let (item, ty, contract) = check::check(&program).unwrap();
    let mut run = runtime::prepare(&program, &contract, item, ty, false);
    let calls = crate::loops::native_calls();
    crate::loops::force_native(true);
    for (start, xs, limit, expected) in [
        (0i64, vec![3, 7], 2, Ok(10i64)),
        (-9, vec![1, 4, 6], 3, Ok(2)),
        (i64::MAX, vec![1, 0], 1, Err("overflow")),
        (4, vec![1, 2, 3], 2, Err("iteration budget")),
        (-1, vec![7], 1, Ok(6)),
    ] {
        let input = runtime::arguments(&program, item, &json!({"start":start,"xs":xs}).to_string())
            .unwrap();
        let got = run(
            input,
            Grants {
                max_steps: limit,
                ..Default::default()
            },
        );
        match expected {
            Ok(value) => assert_eq!(got.unwrap(), value),
            Err(message) => assert!(format!("{:#}", got.unwrap_err()).contains(message)),
        }
    }
    crate::loops::force_native(false);
    assert_eq!(crate::loops::native_calls(), calls + 5);
}

#[test]
fn unsupported_indexed_access_keeps_bounds_and_order() {
    let source = "task test(xs:int[]) {
        let values = [11, 23]
        let total = 0
        for x in xs { total += values[x] }
        return total
    }";
    let count = crate::loops::native_calls();
    crate::loops::force_native(true);
    assert_eq!(task(source, &json!([1, 0]), 2, false).unwrap(), 34);
    for (xs, limit, reason) in [
        (json!([2, 0]), 1, "out of bounds"),
        (json!([-1]), 1, "negative index"),
        (json!([0, 2]), 1, "iteration budget"),
    ] {
        let err = task(source, &xs, limit, false).unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    crate::loops::force_native(false);
    assert_eq!(crate::loops::native_calls(), count);
}

fn compare_interpreted(source: &str, input: Value, table: bool) {
    let slow = source.replace("for x in xs {", "for x in xs { if false { break }\n");
    let fast = source.replace("for x in xs {", "for x in xs {\n");
    assert_ne!(slow, fast);
    for budget in 0..=input.as_array().unwrap().len() + 1 {
        assert_eq!(
            task(&fast, &input, budget, table),
            task(&slow, &input, budget, table),
            "source={source}, input={input}, budget={budget}"
        );
    }
}

#[test]
fn guarded_totals_preserve_overflow_budget_and_aliasing() {
    for (ty, guard, input) in [
        ("bool", "x", json!([true, false, true, true])),
        (
            "string",
            r#"x.contains("w") and x.endsWith("π")"#,
            json!(["wπ", "no", "wπ", "wπ"]),
        ),
    ] {
        for (start, delta, add) in [
            (5, 2, "delta"),
            (-2, -9, "delta"),
            (0, 0, "delta"),
            (i64::MAX - 1, 1, "delta"),
            (i64::MIN + 2, -2, "delta"),
            (4, 0, "n"),
            (i64::MAX / 2, 0, "n"),
        ] {
            let source = format!("task total(xs:{ty}[]) {{\nlet n = {start}\nlet delta = {delta}\nfor x in xs {{\nif {guard} {{ n += {add} }}\n}}\nreturn n\n}}");
            compare_interpreted(&source, input.clone(), false);
            if start == 5 {
                assert_eq!(task(&source, &input, 4, false).unwrap(), 11);
            }
        }
    }
}

#[test]
fn joined_text_tests_do_not_overwrite_named_boolean_slots() {
    let src = r#"task flags(xs:string[]) {
        let enabled = true
        let n = 0
        for x in xs {
            let first = x.startsWith("x")
            if first and x.endsWith("z") { n += 1 }
            if first { n += 10 }
            if enabled and (x == "y" or x.contains("z")) { n += 100 }
            if enabled { n += 1000 }
        }
        return n
    }"#;
    let xs = json!(["x", "y", "xz", ""]);
    compare_interpreted(src, xs.clone(), false);
    assert_eq!(task(src, &xs, 4, false).unwrap(), 4221);
}

#[test]
fn split_fields_and_character_counts_preserve_checked_semantics() {
    let input = json!(["worker π", "worker", "a  b", " ", "", "🚀 e\u{301}"]);
    compare_interpreted(include_str!("length.jlt"), input.clone(), false);
    compare_interpreted(include_str!("first.jlt"), input.clone(), false);
    let source = r#"task size(xs:string[]) {
        let n = 0
        let separator = "→"
        let index = 1
        for x in xs {
            if x != "" and x.split(separator)[index].startsWith("π") {
                let part = x.split(separator)[index]
                n += part.split(" ")[0].length()
            }
        }
        return n
    }"#;
    let good = json!(["", "a→π🚀 ok", "b→", "→π", "e→→π"]);
    compare_interpreted(source, good.clone(), false);
    assert_eq!(task(source, &good, 5, false).unwrap(), 3);
    compare_interpreted(source, json!(["", "no delimiter", "π"]), false);
    compare_interpreted(&source.replace("index = 1", "index = -1"), good, false);
    let empty = include_str!("first.jlt")
        .replace(r#"x.split(" ")[0] == "worker""#, r#"x.split("")[1] == "π""#);
    compare_interpreted(&empty, json!(["π", "πa", "→", ""]), false);
    let over = json!([" ".repeat(crate::runtime::MAX_FIELDS)]);
    let error = task(include_str!("first.jlt"), &over, 1, false).unwrap_err();
    assert!(error.contains("split exceeds"), "{error}");
}

#[test]
fn while_tests_run_before_the_budget_and_indexed_errors_keep_their_lines() {
    let original = include_str!("indexed.jlt");
    for source in [
        original.to_owned(),
        original.replace("i < xs.count()", "i < xs.count() and xs[i] != 0"),
        original.replace("i < xs.count()", "i <= xs.count()"),
        original.replace("i < xs.count()", "xs[i] != 0"),
        original.replace("i = 0", "i = -1"),
        original.replace(
            "total += xs[i]",
            "if xs[i] > 0 { total += 8 / (xs[i] - 1) }",
        ),
        original.replace("i += 1", "i += 0"),
    ] {
        // Unreachable control flow forces evaluation without shifting lines.
        let slow = source.replacen(" {\n    ", " { if false { break }\n    ", 1);
        assert_ne!(slow, source);
        for input in [
            json!([]),
            json!([1, 0, 3]),
            json!([i64::MAX, 1]),
            json!([-5, 2, 3]),
        ] {
            for budget in 0..=4 {
                assert_eq!(
                    task(&source, &input, budget, false),
                    task(&slow, &input, budget, false),
                    "{source}, {input}, {budget}"
                );
            }
        }
    }
}

#[test]
fn text_predicates_match_reference_including_overflow_order() {
    let lines = include_str!("lines.jlt");
    let input = json!([
        "",
        "ERROR",
        "πERROR",
        "π",
        "ERRORπ",
        "eRRor",
        "EERROR",
        "EEERRERROR",
        "EEEE",
        "EπEERROR",
        "  ERROR  ",
        "\u{2003}π\t",
        "x".repeat(32) + "ERROR"
    ]);
    for predicate in [
        r#"x.contains("ERROR")"#,
        r#"x.contains("")"#,
        r#"x.contains("π")"#,
        r#"x.contains("ERROR") and x.contains("π")"#,
        r#"x.contains("π") or x.contains("ERROR")"#,
        r#"x.contains("") and x.contains("EE")"#,
        r#"x.contains("EERROR") or x.contains("")"#,
        r#"x.trim().contains("π")"#,
        r#"x.trim().endsWith("ERROR")"#,
        r#"x.trim() == "π""#,
        r#"x.startsWith("ERROR")"#,
        r#"x.endsWith("π")"#,
        r#"x == "π""#,
        r#"x != "π""#,
    ] {
        let source = lines.replace(r#"x.contains("ERROR")"#, predicate);
        compare_interpreted(&source, input.clone(), false);
        let fields = format!(
            "type Sample = {{ message: string }}\n{}",
            source
                .replace("string[]", "Sample[]")
                .replace(predicate, &predicate.replace('x', "x.message"))
        );
        let rows = input
            .as_array()
            .unwrap()
            .iter()
            .map(|m| json!({"message":m}))
            .collect();
        compare_interpreted(&fields, Value::Array(rows), true);
    }
    compare_interpreted(
        &lines.replace("total = 0", "total = 9223372036854775807"),
        input,
        false,
    );
    compare_interpreted(lines, json!([]), false);
    let doubled = lines
        .replace("total = 0", "total = 3")
        .replace("total += 1", "total += total");
    compare_interpreted(&doubled, json!(["ERROR", "ok", "ERROR", "ERROR"]), false);
    let captured = include_str!("capture.jlt").replace("total = 0", "total = 9223372036854775806");
    compare_interpreted(&captured, json!(["ERROR", "ERROR", "ok"]), false);
    for expr in [
        r#"x.contains("a") and x.endsWith("z")"#,
        r#"x.contains("a") or x.endsWith("z")"#,
        r#"x.contains("a") and (x.endsWith("z") or x.startsWith("π"))"#,
        r#"(x.startsWith("π") and x.endsWith("a")) or x.contains("z")"#,
    ] {
        let source = lines.replace(r#"x.contains("ERROR")"#, expr);
        compare_interpreted(&source, json!(["", "a", "πa", "πaz", "z", "ba"]), false);
    }
}

#[test]
fn grouping_preserves_aliases_checked_arithmetic_and_budget_order() {
    let source = include_str!("group.jlt");
    let data = json!([{"team":"π","value":-4},{"team":"","value":10},{"team":"π","value":7}]);
    compare_interpreted(source, data.clone(), true);
    let seeded = source
        .replace(
            "= {}",
            r#"= {"π": 30}
  let copy = totals"#,
        )
        .replace("?? 0", "?? 17")
        .replace("return totals", "return {totals,copy}");
    compare_interpreted(&seeded, data, true);
    compare_interpreted(source, json!([]), true);
    compare_interpreted(
        source,
        json!([{"team":"z","value":i64::MAX},{"team":"z","value":1},{"team":"z","value":-1}]),
        true,
    );
}

#[test]
fn fallback_keeps_original_columns_and_disjoint_bindings() {
    let src = r#"type Sample = { team:string, value:int }
        task test(xs:Sample[]) {
            let source = xs
            let log = ""
            for row in source {
                source = xs.take(1)
                if row.value == 0 { continue }
                if row.value > 0 {
                    let tmp = row.team
                    log = log + tmp
                } else {
                    let tmp = row.value
                    log = log + "{tmp}"
                }
            }
            return {log, size: source.count()}
        }"#;
    let input = json!([{"team":"a","value":1},{"team":"b","value":0},{"team":"c","value":-3},{"team":"d","value":4}]);
    assert_eq!(
        task(src, &input, 4, true).unwrap(),
        json!({"log":"a-3d","size":1})
    );
    assert!(task(src, &input, 3, true)
        .unwrap_err()
        .contains("iteration budget"));
}

#[test]
fn line_arguments_validate_each_element_and_screen_before_filtering() {
    let source = include_str!("lines.jlt");
    let mut program = syntax::parse(source, false).unwrap();
    check::builtins(&mut program.records).unwrap();
    let (entry, _, _) = check::check(&program).unwrap();
    for (input, reason) in [
        (r#"{"xs":["ERROR",false,"ok"]}"#, "xs[1]: expected string"),
        (
            r#"{"xs":["ok","contact@example.com"]}"#,
            "sensitive data blocked",
        ),
        (r#"{"xs":["ERROR",null]}"#, "xs[1]: expected string"),
    ] {
        let err = runtime::arguments(&program, entry, input)
            .err()
            .expect("invalid or sensitive input");
        assert!(format!("{err:#}").contains(reason), "{err:#}");
    }
}

#[test]
fn push_selection_preserves_order_snapshots_and_limits() {
    let selected = include_str!("push.jlt").replace("kept.sum()", "kept");
    for input in [json!([]), json!([0, -1]), json!([5, -1, 3, 5, 0, 2])] {
        compare_interpreted(&selected, input, false);
    }
    let mixed = json!([5, -1, 3, 5, 0, 2]);
    assert_eq!(
        task(&selected, &mixed, 6, false).unwrap(),
        json!([5, 3, 5, 2])
    );
    let same = r#"task append(xs: int[]) {
        let data = xs
        let before = data
        for x in data { if x > 0 { data.push(x) } }
        return {before, data}
    }"#;
    assert_eq!(
        task(same, &mixed, 6, false).unwrap(),
        json!({"before":mixed,"data":[5,-1,3,5,0,2,5,3,5,2]})
    );
    assert!(task(same, &mixed, 5, false)
        .unwrap_err()
        .contains("iteration budget"));
    compare_interpreted(
        "task run(xs:bool[]) {
        let out:bool[] = []
        for x in xs { if not x { out.push(x) } }
        return out
    }",
        json!([true, false, true, false]),
        false,
    );
    compare_interpreted(
        "task run(xs:float64[]) {
        let out:float64[] = []
        for x in xs { if x <= 1.5 { out.push(x) } }
        return out
    }",
        json!([1.5, 1.75, -1.0]),
        false,
    );
    compare_interpreted(
        r#"type Sample = { id:int, name:string, active:bool }
    task run(xs: Sample[]) {
        let out: Sample[] = []
        for x in xs { if x.active and x.id > 0 { out.push(x) } }
        let copy = out
        out.push(Sample {id:99,name:"end",active:false})
        return {out,copy}
    }"#,
        json!([{"id":3,"name":"a","active":true},{"id":0,"name":"b","active":true},
               {"id":7,"name":"c","active":false},{"id":1,"name":"π","active":true}]),
        true,
    );
}

#[test]
fn push_fallback_keeps_earlier_failure_before_budget_exhaustion() {
    let source = "task run(xs:int[]) {
        let out:int[] = []
        for x in xs { if x > 0 { out.push(10 / (x - 1)) } }
        return out
    }";
    assert!(task(source, &json!([1, 2]), 1, false)
        .unwrap_err()
        .contains("division by zero"));
    assert!(task(source, &json!([2, 1]), 1, false)
        .unwrap_err()
        .contains("iteration budget"));
}

#[test]
fn retained_line_snapshots_match_the_evaluator() {
    let src = include_str!("retain.jlt").replace("return kept.count()", "return kept");
    let input = json!(["ERROR", "healthy", "π ERROR π", "ERROR", ""]);
    for predicate in [
        r#"x.contains("ERROR")"#,
        r#"x.contains("")"#,
        r#"x.startsWith("π")"#,
        r#"x.endsWith("π")"#,
        r#"x == "ERROR""#,
        r#"x != "ERROR""#,
    ] {
        let script = src.replace(r#"x.contains("ERROR")"#, predicate);
        compare_interpreted(&script, input.clone(), false);
    }
    for array in [json!([]), json!(["none"]), json!(["ERROR", "ERROR"])] {
        compare_interpreted(&src, array, false);
    }
    let script = src.replace("return kept", r#"let snapshot = kept
  kept.push("later")
  let shorter: string[] = []
  for s in snapshot { if s.startsWith("ERR") { shorter.push(s) } }
  return {kept, total:snapshot.count(), first:snapshot[0], last:snapshot.get(2), missing:snapshot.get(3), head:snapshot.take(2), joined:snapshot.join("|"), shorter}"#);
    assert_eq!(
        task(&script, &input, 8, false).unwrap(),
        json!({
            "kept":["ERROR","π ERROR π","ERROR","later"], "total":3, "first":"ERROR",
            "last":"ERROR","missing":null,"head":["ERROR","π ERROR π"],
            "joined":"ERROR|π ERROR π|ERROR","shorter":["ERROR","ERROR"]
        })
    );
    let seeded = src.replace("= []", r#"= ["seed"]"#);
    compare_interpreted(&seeded, input, false);
}

#[test]
fn checked_map_increment_preserves_keys_aliases_and_failure_order() {
    let source = r#"type Sample = { fromKey: string, toKey: string, delta: int }
    task counts(xs: Sample[]) {
        let totals: Map<string, int> = { "a": 11 }
        let before = totals
        let initial = 3
        for x in xs {
            totals[x.toKey] = (totals.get(x.toKey) ?? initial) + x.delta
            initial += 1
        }
        return { before, totals }
    }"#;
    let rows = json!([
        {"fromKey":"b", "toKey":"a", "delta":1},
        {"fromKey":"a", "toKey":"π", "delta":-1},
        {"fromKey":"π", "toKey":"a", "delta":2},
        {"fromKey":"a", "toKey":"π", "delta":3}
    ]);
    compare_interpreted(source, rows.clone(), true);
    compare_interpreted(
        &source.replace("get(x.toKey)", "get(x.fromKey)"),
        rows.clone(),
        true,
    );
    compare_interpreted(
        &source.replace("totals.get", "before.get"),
        rows.clone(),
        true,
    );
    compare_interpreted(
        source,
        json!([{"fromKey":"b","toKey":"a","delta":i64::MAX}]),
        true,
    );
    compare_interpreted(
        &source.replace("+ x.delta", "+ (1 / (x.delta - 2))"),
        rows,
        true,
    );
}

#[test]
fn composed_predicates_and_writes_match_the_statement_evaluator() {
    let data = json!([
        "",
        "π",
        "worker 1 ok",
        "worker 2 ERROR",
        "worker 3 ok",
        "πERROR"
    ]);
    for source in [
        include_str!("both.jlt"),
        include_str!("capture.jlt"),
        include_str!("branch.jlt"),
        include_str!("alternate.jlt"),
        r#"task split(xs:string[]) {
           let needle = "π"
           let kept:string[] = []
           let other:string[] = []
           let totals:Map<string,int> = {}
           let n = 0
           for x in xs {
               let key = x
               if x.startsWith(needle) or x == "" {
                   totals[key] = (totals.get(x) ?? 1) + n
                   kept.push(x)
                   n += 1
               } else {
                   other.push(x)
                   if not x.endsWith("ok") { kept.push(x) }
               }
           }
           return {kept, other, totals, n}
        }"#,
    ] {
        compare_interpreted(source, data.clone(), false);
    }
    let rows = json!([{"team":"π","value":0},{"team":"z","value":i64::MAX},
                     {"team":"z","value":1},{"team":"π","value":-1}]);
    for source in [
        include_str!("conditional.jlt"),
        include_str!("frequency.jlt"),
        include_str!("selected.jlt"),
        r#"type Sample = {team:string,value:int}
        task counts(xs:Sample[]) {
            let n = 0
            for x in xs {
                if x.team != "π" and 1 / x.value == 1 { n += 1 }
            }
            return n
        }"#,
    ] {
        compare_interpreted(source, rows.clone(), true);
    }
}

#[test]
fn projected_count_preserves_errors_and_materialization_order() {
    let lines = json!(["π", "a", "πa", ""]);
    let source = r#"task project(xs:string[]) {
        let word = "π"
        let kept = xs.filter(x => x.contains(word) and x != word)
        let flags = kept.map(x => x.endsWith("a"))
        return {kept, flags}
    }"#;
    assert_eq!(
        task(source, &lines, 5, false).unwrap(),
        json!({"kept":["πa"],"flags":[true]})
    );
    assert!(task(source, &lines, 4, false)
        .unwrap_err()
        .contains("iteration budget"));
    for expr in [
        "xs.map(x => 8 / x).count()",
        "xs.filter(x => 8 / x > 1).count()",
    ] {
        let src = format!("task project(xs:int[]) {{ return {expr} }}");
        assert!(task(&src, &json!([0, 1]), 1, false)
            .unwrap_err()
            .contains("division by zero"));
        assert!(task(&src, &json!([1, 0]), 1, false)
            .unwrap_err()
            .contains("iteration budget"));
    }
}
