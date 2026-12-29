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
