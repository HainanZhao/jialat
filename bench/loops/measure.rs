// This module is only built in the CLI unit test executable. Its benchmark
// runs alone, so the allocation probe does not count concurrent tests.
use crate::{
    check,
    rows::Rows,
    runtime::{self, Data, Grants},
    syntax,
};
use serde_json::{json, Value};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
struct Counting;
#[global_allocator]
static ALLOCATOR: Counting = Counting;

// SAFETY: all memory operations use System with the caller's original
// pointers and layouts. Counting only touches non-allocating atomics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ACTIVE.load(Relaxed) {
            ALLOCS.fetch_add(1, Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ACTIVE.load(Relaxed) {
            ALLOCS.fetch_add(1, Relaxed);
        }
        unsafe { System.realloc(ptr, layout, size) }
    }
}

fn input(kind: &str, n: usize) -> String {
    let pattern: Vec<_> = (0..100)
        .map(|i| {
            let x = i - 50;
            match kind {
                "int" | "push" | "indexed" => x.to_string(),
                "bool" => (i % 2 == 0).to_string(),
                "record" | "pick" => format!(r#"{{"keep":{},"value":{x}}}"#, i % 2 == 0),
                "lines" | "retain" | "both" | "branch" | "capture" | "filtered" | "alternate"
                | "projected" | "length" => format!(
                    r#""worker {i} {}""#,
                    if i % 5 == 0 { "ERROR" } else { "ok" }
                ),
                "first" => format!(
                    r#""{} {i} ready""#,
                    if i % 3 == 0 { "worker" } else { "client" }
                ),
                "group" | "frequency" | "conditional" | "selected" => {
                    format!(r#"{{"team":"team{}","value":{x}}}"#, i % 10)
                }
                "float" => format!("{x}.0"),
                _ => unreachable!(),
            }
        })
        .collect();
    let mut raw = String::from("[");
    for i in 0..n {
        if i > 0 {
            raw.push(',');
        }
        raw.push_str(&pattern[i % 100]);
    }
    raw.push(']');
    raw
}

fn timed(mut call: impl FnMut() -> Value, expected: &Value) -> (u128, u128, usize) {
    let start = Instant::now();
    let result = call();
    let first = start.elapsed().as_nanos();
    assert_eq!(&result, expected);
    ALLOCS.store(0, Relaxed);
    ACTIVE.store(true, Relaxed);
    let result = call();
    ACTIVE.store(false, Relaxed);
    let allocations = ALLOCS.load(Relaxed);
    assert_eq!(&result, expected);
    let count = (2_000_000 / first.max(1)).clamp(1, 2000);
    let mut samples = [0; 5];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..count {
            black_box(call());
        }
        *sample = start.elapsed().as_nanos() / count;
    }
    samples.sort_unstable();
    (first, samples[2], allocations)
}

#[test]
#[ignore = "run via bench/loops/run.py in isolation"]
fn prepared() {
    for (kind, source, per_hundred) in [
        ("int", include_str!("int.jlt"), json!(1225)),
        ("bool", include_str!("bool.jlt"), json!(50)),
        ("record", include_str!("record.jlt"), json!(-50)),
        ("float", include_str!("float.jlt"), json!(83350.0)),
        ("lines", include_str!("lines.jlt"), json!(20)),
        ("group", include_str!("group.jlt"), Value::Null),
        ("push", include_str!("push.jlt"), json!(1225)),
        ("pick", include_str!("pick.jlt"), json!(50)),
        ("retain", include_str!("retain.jlt"), json!(20)),
        ("both", include_str!("both.jlt"), json!(20)),
        ("branch", include_str!("branch.jlt"), json!(180)),
        ("capture", include_str!("capture.jlt"), json!(20)),
        ("filtered", include_str!("filtered.jlt"), json!(20)),
        ("frequency", include_str!("frequency.jlt"), Value::Null),
        ("conditional", include_str!("conditional.jlt"), Value::Null),
        ("alternate", include_str!("alternate.jlt"), json!(21)),
        ("selected", include_str!("selected.jlt"), json!(1110)),
        ("projected", include_str!("projected.jlt"), json!(100)),
        ("length", include_str!("length.jlt"), json!(1250)),
        ("indexed", include_str!("indexed.jlt"), json!(-50)),
        ("first", include_str!("first.jlt"), json!(34)),
    ] {
        let mut program = syntax::parse(source, false).unwrap();
        check::builtins(&mut program.records).unwrap();
        let (entry, ty, contract) = check::check(&program).unwrap();
        let mut small_allocations = 0;
        for n in [0, 1000, 100_000, 1_000_000] {
            let raw = input(kind, n);
            let args = format!(r#"{{"xs":{raw}}}"#);
            let start = Instant::now();
            let inputs = if matches!(
                kind,
                "record" | "pick" | "group" | "frequency" | "conditional" | "selected"
            ) {
                let fields = program.records.get("Sample").unwrap();
                vec![Data::Table(Rc::new(
                    Rows::decode(fields, &raw).unwrap().unwrap(),
                ))]
            } else {
                runtime::arguments(&program, entry, &args).unwrap()
            };
            let decode = start.elapsed().as_nanos();
            let expected = match per_hundred.as_i64() {
                _ if per_hundred.is_null() => {
                    let mut totals = serde_json::Map::new();
                    if n > 0 {
                        for i in 0..10 {
                            totals.insert(
                                format!("team{i}"),
                                json!(
                                    match kind {
                                        "frequency" => 10,
                                        "conditional" => 100 + 5 * i,
                                        _ => 10 * i - 50,
                                    } * (n as i64 / 100)
                                ),
                            );
                        }
                    }
                    Value::Object(totals)
                }
                Some(value) => json!(value * (n as i64 / 100)),
                None => json!(per_hundred.as_f64().unwrap() * (n / 100) as f64),
            };
            let mut run = runtime::prepare(&program, &contract, entry, ty.clone(), false);
            let calls = crate::loops::native_calls();
            let (first, ns, allocs) = timed(
                || {
                    run(
                        black_box(inputs.clone()),
                        Grants {
                            max_steps: n,
                            ..Default::default()
                        },
                    )
                    .unwrap()
                },
                &expected,
            );
            let native =
                contract.kernels.contains(&entry.name) || crate::loops::native_calls() > calls;
            if n == 100_000 && matches!(kind, "int" | "bool" | "record") {
                assert!(!native, "{kind} did not exercise the slot interpreter");
            }
            if n == 1_000_000
                && usize::BITS == 64
                && matches!(kind, "int" | "bool" | "record" | "float")
            {
                assert!(native, "{kind} not compiled");
            }
            if n == 1000 {
                small_allocations = allocs;
            } else if n > 1000 {
                assert!(
                    allocs <= small_allocations,
                    "{kind} allocations grew from {small_allocations} to {allocs}"
                );
            }
            println!(
                "LOOP {}",
                json!({"kind":kind,"n":n,"ns":ns,"first_ns":first,
                "allocations":allocs,"decode_ns":decode,"value":expected,"native":native})
            );
        }
    }
}
