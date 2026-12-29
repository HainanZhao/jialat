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
