use super::{invoke, Workspace};
use serde_json::{json, Value};
use std::fs;

fn probe(source: &str, mode: &str, ok: bool) -> Value {
    let python = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| {
            p.join(if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            })
        })
        .find(|p| p.is_absolute() && p.is_file())
        .expect("Python 3 for test peer");
    // The first launch of an interpreter can outlast the short time limit.
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        std::process::Command::new(&python)
            .args(["-I", "-c", "import sys,time"])
            .output()
            .unwrap();
    });
    let ws = Workspace::new();
    let program = r#"import sys,time
with open('calls','a') as f: f.write('x')
mode=sys.argv[1]
sys.stdout.buffer.write(b'x'*{'overflow':140000,'large':18424,'limit':131072}.get(mode,0))
sys.stderr.buffer.write(b'error: example\n')
sys.stderr.flush()
if mode=='timeout': time.sleep(20)
sys.exit(1)"#;
    let args = json!(["-I", "-B", "-c", program, mode]).to_string();
    let result = invoke(
        &[
            "run",
            "-",
            "--tool",
            python.to_str().unwrap(),
            "--tool-cwd",
            ws.path(),
            "--tool-args",
            &args,
            "--timeout-ms",
            if mode == "timeout" { "3000" } else { "10000" },
        ],
        source,
        ok,
    );
    let calls = fs::read_to_string(ws.0.join("calls"));
    assert_eq!(calls.ok().as_deref(), Some("x"), "{mode}: {result}");
    result
}

#[test]
fn incomplete_stream_access_is_fatal_even_through_a_helper_or_catch() {
    for mode in ["overflow", "timeout"] {
        for source in [
            "let r = tool.run()\nreturn r.stderr",
            "return text.lines(tool.run().stdout)",
            "function read(r: Run): string { return r.stderr }\ntask test() needs tool: Tool { let r = try tool.run()\nreturn read(r) }",
            "let r = tool.run() catch err => tool.run()\nreturn r.stderr",
        ] {
            let error=probe(source,mode,false);
            assert_eq!(error["phase"],"execute");
            assert!(error["error"].as_str().unwrap().contains("incomplete capture"));
        }
        let result = probe(
            "let r = tool.run()\nreturn {code:r.exitCode, timed:r.timedOut, complete:r.complete}",
            mode,
            true,
        );
        assert_eq!(
            result,
            json!({"code":if mode=="timeout" {-1} else {1},"timed":mode=="timeout","complete":false})
        );
    }
}

#[test]
fn direct_run_preserves_outcome_and_omitted_bytes_without_reexecution() {
    for (mode, size) in [("large", 18424), ("limit", 131072), ("overflow", 140000)] {
        let reply = probe("return tool.run()", mode, true);
        assert_eq!(
            reply,
            json!({"exitCode":1,"timedOut":false,"complete":mode!="overflow",
            "stdoutOmittedBytes":size,"stderrOmittedBytes":15})
        );
    }
    assert_eq!(
        probe("return tool.run().stderr", "large", true),
        "error: example\n"
    );
    assert_eq!(probe("return tool.run().stdout", "empty", true), "");
    let reply = probe("return tool.run()", "timeout", true);
    assert_eq!(reply["timedOut"], true);
    assert_eq!(reply["complete"], false);
    assert!(reply.get("stdout").is_none() && reply.get("stderr").is_none());
    assert_eq!(reply.get("stdoutOmittedBytes"), Some(&Value::Null));
}

#[test]
fn oversized_nested_run_keeps_the_surrounding_result() {
    let result = probe(
        "let r = tool.run()\nreturn {build:r, code:r.exitCode}",
        "large",
        true,
    );
    assert_eq!(result["build"]["stdoutOmittedBytes"], 18424);
    assert_eq!(result["code"], 1);
}

#[test]
fn incomplete_run_round_trips_through_a_typed_record() {
    let source = "type Result = { build: Run }\nlet r = tool.run()\nlet t = Result { build: r }\nreturn t.build.complete";
    assert_eq!(probe(source, "overflow", true), false);
    let error = probe(
        &source.replace("t.build.complete", "t.build.stdout"),
        "overflow",
        false,
    );
    assert!(error["error"]
        .as_str()
        .unwrap()
        .contains("incomplete capture"));
}

fn suite(mode: &str) -> Value {
    let python = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| {
            p.join(if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            })
        })
        .find(|p| p.is_absolute() && p.is_file())
        .unwrap();
    let ws = Workspace::new();
    let program = r#"import sys
with open('calls','a') as f: f.write('x')
mode=sys.argv[1]
if mode=='cargo':
    print("running 121 tests")
    for i in range(120): print("test small"+str(i)+" ... ok")
    print("test math::adds ... FAILED\n\nfailures:\n\n---- math::adds stdout ----\nthread 'math::adds' panicked at src/math.rs:7:14:\nassertion failed: wrong sum")
    print("test result: FAILED. 120 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s")
elif mode=='tap':
    import os
    print(f"not ok 1 - rejects empty input\n  location: '{os.getcwd()}/src/test.ts:14:3'\n  error: 'expected empty'\n# pass 120\n# fail 1")
elif mode=='python':
    print('FAIL: test_neg (tests.Test)\n----\nTraceback (most recent call last):\n  File "test.py", line 4, in test_neg\nAssertionError: unexpected negative\nRan 121 tests in 0.01s\n\nFAILED (failures=1)',file=sys.stderr)
elif mode=='sensitive':
    print('pass'+'word=PlantedMarker')
    print('unrelated failure',file=sys.stderr)
elif mode=='too-long':
    print('hidden body'*20000)
elif mode=='json':
    print('{"passed":120,"failed":1,"failures":[{"name":"test-one","message":"bad request","path":"module.c","line":20}]}')
else:
    print('loading\n' * 2000)
    print('setup failed: missing fixture',file=sys.stderr)
sys.exit(1)"#;
    let args = json!(["-I", "-B", "-c", program, mode]).to_string();
    let result = invoke(
        &[
            "eval",
            "project.test()",
            "--test-program",
            python.to_str().unwrap(),
            "--project-root",
            ws.path(),
            "--test-args",
            &args,
        ],
        "",
        true,
    );
    assert_eq!(fs::read_to_string(ws.0.join("calls")).unwrap(), "x");
    result
}

#[test]
fn failures_include_evidence_for_each_supported_test_format() {
    for (mode, name, path, line, msg) in [
        ("cargo", "math::adds", "src/math.rs", 7, "wrong sum"),
        (
            "tap",
            "rejects empty input",
            "src/test.ts",
            14,
            "expected empty",
        ),
        (
            "python",
            "test_neg (tests.Test)",
            "test.py",
            4,
            "unexpected negative",
        ),
        ("json", "test-one", "module.c", 20, "bad request"),
    ] {
        let t = suite(mode);
        assert_eq!(t["recognized"], true, "{mode}");
        assert_eq!(t["status"], "failed");
        assert_eq!(t["passed"], 120);
        assert_eq!(t["failed"], 1);
        let first = &t["failures"][0];
        assert_eq!(first["name"], name);
        assert_eq!(first["path"], path);
        assert_eq!(first["line"], line);
        assert!(first["message"].as_str().unwrap().contains(msg));
        assert!(!t.to_string().contains("small119"));
    }
}

#[test]
fn unknown_setup_failure_retains_screened_stderr_and_null_counts() {
    let t = suite("setup");
    assert_eq!(t["recognized"], false);
    assert_eq!(t["status"], "failed");
    assert!(t["passed"].is_null() && t["failed"].is_null());
    assert!(t["stderrTail"].as_str().unwrap().contains("setup failed"));
    assert_eq!(t["truncated"], true);
    assert_eq!(t["run"]["exitCode"], 1);
    for mode in ["sensitive", "too-long"] {
        let t = suite(mode);
        assert_eq!(t["withheld"], true);
        assert_eq!(t["run"]["exitCode"], 1);
        assert!(t["stderrTail"].is_null() && t["stdoutTail"].is_null());
        assert!(!t.to_string().contains("PlantedMarker"));
        assert!(!t.to_string().contains("hidden body"));
    }
}
