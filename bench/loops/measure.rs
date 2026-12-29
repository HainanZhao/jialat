// This module is only built in the CLI unit test executable. Its benchmark
// runs alone, so the allocation probe does not count concurrent tests.
use crate::{
    check, jit,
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
                "int" => x.to_string(),
                "bool" => (i % 2 == 0).to_string(),
                "record" => format!(r#"{{"keep":{},"value":{x}}}"#, i % 2 == 0),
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
    ] {
        let mut program = syntax::parse(source, false).unwrap();
        check::builtins(&mut program.records).unwrap();
        let (entry, ty, contract) = check::check(&program).unwrap();
        let mut small_allocations = 0;
        for n in [0, 1000, 1_000_000] {
            let raw = input(kind, n);
            let args = format!(r#"{{"xs":{raw}}}"#);
            let start = Instant::now();
            let inputs = if kind == "record" {
                let fields = program.records.get("Sample").unwrap();
                vec![Data::Table(Rc::new(
                    Rows::decode(fields, &raw).unwrap().unwrap(),
                ))]
            } else {
                runtime::arguments(&program, entry, &args).unwrap()
            };
            let decode = start.elapsed().as_nanos();
            let expected = match per_hundred.as_i64() {
                Some(value) => json!(value * (n as i64 / 100)),
                None => json!(per_hundred.as_f64().unwrap() * (n / 100) as f64),
            };
            let native = contract.kernels.contains(&entry.name);
            let mut jit = native.then(|| jit::Engine::new().unwrap());
            let (first, ns, allocs) = timed(
                || {
                    if let Some(engine) = &mut jit {
                        let mut budget = n;
                        json!(engine.call(entry, black_box(&inputs), &mut budget).unwrap())
                    } else {
                        runtime::run(
                            &program,
                            &contract,
                            entry,
                            black_box(inputs.clone()),
                            Grants {
                                max_steps: n,
                                ..Default::default()
                            },
                            ty.clone(),
                            false,
                        )
                        .unwrap()
                    }
                },
                &expected,
            );
            if n == 1000 {
                small_allocations = allocs;
            } else if n == 1_000_000 {
                assert!(
                    allocs <= small_allocations,
                    "{kind} allocations grew with loop length"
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
