use super::{invoke, run, Workspace};
use std::fs;

struct Job {
    scripts: Workspace,
    out: Workspace,
    log: Workspace,
}

const FIRST: &str =
    "permissions { out.create }\nout.create(\"first.txt\",\"published\")\nreturn true";
const LAST: &str = "permissions { out.create }\nreturn out.create(\"last.txt\",\"ready\")";

impl Job {
    fn new() -> Self {
        let job = Self {
            scripts: Workspace::new(),
            out: Workspace::new(),
            log: Workspace::new(),
        };
        fs::remove_dir(&job.log.0).unwrap();
        run(&["journal", "init", job.log.path()]);
        job.scripts.write("prepare.jlt", FIRST);
        job.scripts.write("finish.jlt", LAST);
        job
    }
    fn args(&self, action: &str, extra: &[&str]) -> Vec<String> {
        let first = self.scripts.0.join("prepare.jlt");
        let last = self.scripts.0.join("finish.jlt");
        [
            "workflow",
            action,
            first.to_str().unwrap(),
            last.to_str().unwrap(),
            "--allow",
            "out.create",
            "--write-root",
            self.out.path(),
            "--allow-create",
            "--journal",
            self.log.path(),
            "--request-id",
            "job-1",
        ]
        .iter()
        .chain(extra)
        .map(|s| s.to_string())
        .collect()
    }
    fn call(&self, action: &str, extra: &[&str], ok: bool) -> super::Value {
        let args = self.args(action, extra);
        invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), "", ok)
    }
    fn receipt(&self) -> super::Value {
        run(&[
            "receipt",
            "--request-id",
            "job-1",
            "--journal",
            self.log.path(),
        ])
    }
}

#[test]
fn strict_preflight_rejects_shared_output_names_before_the_first_step() {
    let job = Job::new();
    for name in ["first.txt", "FIRST.txt"] {
        job.scripts
            .write("finish.jlt", LAST.replace("last.txt", name));
        let error = job.call("plan", &["--require-static-writes"], false);
        assert!(
            error["error"].as_str().unwrap().contains("steps 1 and 2"),
            "{error}"
        );
        let direct = job.call("plan", &[], false);
        assert_eq!(error["error"], direct["error"]);
        assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&job.out.0).unwrap().count(), 0);
    }
}

#[test]
fn default_workflow_checks_pending_outputs_before_reservation() {
    let job = Job::new();
    let plan = job.call("plan", &[], true);
    job.out.write("last.txt", "prior");
    let error = job.call(
        "run",
        &["--approve-plan", plan["planId"].as_str().unwrap()],
        false,
    );
    assert!(!job.out.0.join("first.txt").exists(), "{error}");
    assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
    assert!(error["error"].as_str().unwrap().contains("already exists"));
}

#[test]
fn static_preconditions_cover_all_pending_steps_and_skip_completed_outputs() {
    let job = Job::new();
    let opts = ["--require-static-writes"];
    let plan = job.call("plan", &opts, true);
    assert_eq!(
        plan["steps"][1]["targets"]["out.create"]["paths"],
        super::json!(["last.txt"])
    );
    let go = ["--approve-plan", plan["planId"].as_str().unwrap(), opts[0]];
    job.out.write("last.txt", "other");
    job.call("run", &go, false);
    assert!(!job.out.0.join("first.txt").exists());
    assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
    fs::remove_file(job.out.0.join("last.txt")).unwrap();
    job.call("run", &[&go[..], &["--one"]].concat(), true);
    assert_eq!(job.call("resume", &go, true), "last.txt");
}

#[test]
fn resuming_does_not_reset_call_or_loop_budgets() {
    for (limit, expected) in [
        ("--max-calls", "call budget"),
        ("--max-steps", "iteration budget"),
    ] {
        let job = Job::new();
        job.scripts.write(
            "prepare.jlt",
            FIRST.replace("return true", "for i in [1] { let n = i }\nreturn true"),
        );
        job.scripts.write(
            "finish.jlt",
            LAST.replace(
                "return out.create",
                "for i in [1] { let n = i }\nreturn out.create",
            ),
        );
        let plan = job.call("plan", &[limit, "1"], true);
        let id = plan["planId"].as_str().unwrap();
        let flags = ["--approve-plan", id, limit, "1"];
        job.call("run", &[&flags[..], &["--one"]].concat(), true);
        let err = job.call("resume", &flags, false);
        assert!(err["error"].as_str().unwrap().contains(expected), "{err}");
        assert!(!job.out.0.join("last.txt").exists());
    }
}

#[test]
fn child_process_allowance_is_shared_across_restarts() {
    let job = Job::new();
    let src = "permissions { tool.run }\nreturn tool.run().exitCode == 0";
    job.scripts.write("prepare.jlt", src);
    job.scripts.write("finish.jlt", src);
    let call = |action, extra: &[&str], ok| {
        let mut args = job.args(
            action,
            &[
                &[
                    "--tool",
                    env!("CARGO_BIN_EXE_jialat"),
                    "--tool-args",
                    r#"["--version"]"#,
                    "--tool-cwd",
                    job.scripts.path(),
                    "--max-processes",
                    "1",
                ][..],
                extra,
            ]
            .concat(),
        );
        args[5] = "tool.run".into();
        invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), "", ok)
    };
    let plan = call("plan", &[], true);
    let id = plan["planId"].as_str().unwrap();
    let paused = call("run", &["--approve-plan", id, "--one"], true);
    assert_eq!(paused["remaining"]["processes"], 0);
    let error = call("resume", &["--approve-plan", id], false);
    assert!(
        error["error"].as_str().unwrap().contains("process budget"),
        "{error}"
    );
    assert_eq!(job.receipt()["status"], "failed");
}

#[test]
fn concurrent_handoffs_can_only_commit_the_last_step_once() {
    use std::process::Command;
    let job = Job::new();
    job.scripts.write("finish.jlt", "permissions {}\nreturn 42");
    let plan = job.call("plan", &["--retain-seconds", "0"], true);
    let go = [
        "--approve-plan",
        plan["planId"].as_str().unwrap(),
        "--retain-seconds",
        "0",
    ];
    job.call("run", &[&go[..], &["--one"]].concat(), true);
    let args = job.args("resume", &go);
    let outputs = std::thread::scope(|scope| {
        let run = || {
            Command::new(env!("CARGO_BIN_EXE_jialat"))
                .args(&args)
                .output()
                .unwrap()
        };
        let other = scope.spawn(run);
        [run(), other.join().unwrap()]
    });
    assert_eq!(outputs.iter().filter(|out| out.status.success()).count(), 1);
    for out in outputs {
        if out.status.success() {
            assert_eq!(out.stdout, b"42\n");
        } else {
            assert!(out.stdout.is_empty());
        }
    }
    let receipt = job.receipt();
    assert_eq!(receipt["status"], "completed");
    assert_eq!(receipt["answerState"], "disabled");
    invoke(
        &[
            "resume",
            "--request-id",
            "job-1",
            "--journal",
            job.log.path(),
        ],
        "",
        false,
    );
}

#[test]
fn incomplete_workflow_reservation_requires_reconciliation() {
    let job = Job::new();
    let plan = job.call("plan", &[], true);
    let id = plan["planId"].as_str().unwrap();
    let go = ["--approve-plan", id];
    // Fail publication of the workflow claim after the request is durable.
    let collision = job.log.0.join(format!(".jialat-receipt-{id}.claim"));
    fs::create_dir(&collision).unwrap();
    job.call("run", &go, false);
    fs::remove_dir(collision).unwrap();
    let receipt = job.receipt();
    assert_eq!(receipt["planId"], id);
    assert_eq!(receipt["status"], "unknown");
    assert_eq!(receipt["next"], "reconcile");
    assert!(receipt.get("completed").is_none());
    assert!(receipt.get("nextStep").is_none());
    invoke(
        &[
            "resume",
            "--request-id",
            "job-1",
            "--journal",
            job.log.path(),
        ],
        "",
        false,
    );
    job.call("run", &go, false);
    job.call("resume", &go, false);
    assert_eq!(job.receipt(), receipt);
    assert_eq!(fs::read_dir(&job.out.0).unwrap().count(), 0);
}

#[test]
fn stopped_during_a_step_requires_reconciliation() {
    interrupted_step(false);
}

#[test]
fn failed_completion_after_a_write_never_replays_the_step() {
    interrupted_step(true);
}

fn interrupted_step(fail_publication: bool) {
    use std::process::{Command, Stdio};
    let job = Job::new();
    job.scripts.write(
        "finish.jlt",
        "permissions { repo.waitFile, out.create }\n\
         if repo.waitFile(\"waiting\") { return out.create(\"last.txt\",\"ready\") }\n\
         return \"timeout\"",
    );
    let args = |action, extra: &[&str]| {
        let mut flags = job.args(
            action,
            &[
                &["--root", job.scripts.path(), "--wait-ms", "30000"][..],
                extra,
            ]
            .concat(),
        );
        flags[5] = "out.create,repo.waitFile".into();
        flags
    };
    let invoke_job = |flags: Vec<String>, ok| {
        invoke(
            &flags.iter().map(String::as_str).collect::<Vec<_>>(),
            "",
            ok,
        )
    };
    let plan = invoke_job(args("plan", &[]), true);
    let flags = ["--approve-plan", plan["planId"].as_str().unwrap()];
    let mut child = Command::new(env!("CARGO_BIN_EXE_jialat"))
        .args(args("run", &flags))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let reserved = job.log.0.join(format!(
        ".jialat-receipt-{}.claim",
        plan["steps"][1]["planId"].as_str().unwrap()
    ));
    for _ in 0..1000 {
        if reserved.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(reserved.exists());
    if fail_publication {
        // Block only the final atomic move. The external effect can complete,
        // and even a saved answer must not be mistaken for its receipt.
        let done = reserved.with_extension("done");
        fs::create_dir(&done).unwrap();
        job.scripts.write("waiting", "done");
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("do not repeat"));
        fs::remove_dir(done).unwrap();
        let last = job.out.0.join("last.txt");
        assert_eq!(fs::read(&last).unwrap(), b"ready");
        fs::remove_file(last).unwrap();
    } else {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    fs::remove_file(job.out.0.join("first.txt")).unwrap();
    let receipt = job.receipt();
    assert_eq!(receipt["status"], "unknown");
    assert_eq!(receipt["completed"], 1);
    assert_eq!(receipt["step"], 2);
    assert_eq!(receipt["next"], "reconcile");
    job.scripts.write("waiting", "done");
    invoke_job(args("run", &flags), false);
    invoke_job(args("resume", &flags), false);
    invoke(
        &[
            "resume",
            "--request-id",
            "job-1",
            "--journal",
            job.log.path(),
        ],
        "",
        false,
    );
    assert_eq!(fs::read_dir(&job.out.0).unwrap().count(), 0);
    assert_eq!(receipt, job.receipt());
}

#[test]
fn typed_inputs_and_order_are_bound_even_when_a_step_is_reused() {
    let job = Job::new();
    let src = "permissions {}\ntask check(n:int) { return n > 0 }";
    job.scripts.write("prepare.jlt", src);
    job.scripts.write("finish.jlt", src);
    job.call("plan", &["--args", r#"[{"n":1},{"n":"2"}]"#], false);
    let data = r#"[{"n":1},{"n":2}]"#;
    let plan = job.call("plan", &["--args", data], true);
    let id = plan["planId"].as_str().unwrap();
    job.call(
        "run",
        &["--approve-plan", id, "--args", r#"[{"n":2},{"n":1}]"#],
        false,
    );
    assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
    assert_eq!(
        job.call("run", &["--approve-plan", id, "--args", data], true),
        true
    );
    assert_eq!(job.receipt()["completed"], 2);
}

#[test]
fn resume_skips_a_completed_write_even_if_its_artifact_has_been_consumed() {
    let job = Job::new();
    let plan = job.call("plan", &[], true);
    assert_eq!(plan["steps"][0]["effects"]["out.create"], "change");
    assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
    let id = plan["planId"].as_str().unwrap();
    let go = ["--approve-plan", id];
    job.call("resume", &go, false);
    let paused = job.call("run", &["--approve-plan", id, "--one"], true);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["completed"], 1);
    assert_eq!(paused["nextStep"], 2);
    assert_eq!(paused, job.receipt());
    assert!(job.out.0.join("first.txt").exists());
    assert!(!job.out.0.join("last.txt").exists());
    fs::remove_file(job.out.0.join("first.txt")).unwrap();
    job.call("run", &go, false);
    job.scripts.write("finish.jlt", format!("// edit\n{LAST}"));
    job.call("resume", &go, false);
    let revised = job.call("plan", &[], true);
    let changed = ["--approve-plan", revised["planId"].as_str().unwrap()];
    job.call("resume", &changed, false);
    job.call("run", &changed, false);
    assert!(!job.out.0.join("last.txt").exists());
    job.scripts.write("finish.jlt", LAST);
    assert_eq!(job.call("resume", &go, true), "last.txt");
    assert!(!job.out.0.join("first.txt").exists());
    assert_eq!(job.receipt()["status"], "completed");
    assert_eq!(job.receipt()["completed"], 2);
    fs::remove_file(job.out.0.join("last.txt")).unwrap();
    assert_eq!(
        run(&["resume", id, "--journal", job.log.path()]),
        "last.txt"
    );
    job.call("resume", &go, false);
    assert!(!job.out.0.join("last.txt").exists());
}

#[test]
fn resume_uses_the_checkpoint_without_reopening_consumed_inputs() {
    let job = Job::new();
    job.scripts.write(
        "prepare.jlt",
        r#"permissions { repo.read, out.copy }
        out.copy(repo.read("queued.txt"), "first.txt")
        return true"#,
    );
    job.scripts.write(
        "finish.jlt",
        r#"permissions { repo.read, out.copy }
        return out.copy(repo.read("next.txt"), "last.txt")"#,
    );
    job.scripts.write("queued.txt", "ready");
    job.scripts.write("next.txt", "next");
    let scope = ["--root", job.scripts.path(), "--pin-reads"];
    // The workflow helper supplies a default allow list. Replace it here
    // because both steps use copy instead of create.
    let call = |action, extra: &[&str], ok| {
        let with_scope = [&scope[..], extra].concat();
        let mut args = job.args(action, &with_scope);
        args[5] = "repo.read,out.copy".into();
        invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), "", ok)
    };
    let plan = call("plan", &[], true);
    let id = plan["planId"].as_str().unwrap();
    call("run", &["--approve-plan", id, "--one"], true);
    fs::remove_file(job.scripts.0.join("queued.txt")).unwrap();
    fs::remove_file(job.scripts.0.join("prepare.jlt")).unwrap();
    job.scripts.write("next.txt", "changed");
    call("resume", &["--approve-plan", id], false);
    assert!(!job.out.0.join("last.txt").exists());
    job.scripts.write("next.txt", "next");
    assert_eq!(call("resume", &["--approve-plan", id], true), "last.txt");
    assert_eq!(fs::read(job.out.0.join("last.txt")).unwrap(), b"next");
    assert_eq!(job.receipt()["status"], "completed");
}

#[test]
fn every_step_is_checked_before_the_first_effect() {
    let job = Job::new();
    let plan = job.call("plan", &[], true);
    let id = plan["planId"].as_str().unwrap();
    for bad in [
        "permissions {}\nreturn 1 + false",
        "permissions { repo.read }\nreturn repo.read(\"no\")",
        "return true",
    ] {
        job.scripts.write("finish.jlt", bad);
        job.call("plan", &[], false);
        job.call("run", &["--approve-plan", id], false);
    }
    job.scripts.write("finish.jlt", LAST);
    job.scripts.write("prepare.jlt", "permissions {}\nreturn 1");
    let err = job.call("plan", &[], false);
    assert!(err["error"].as_str().unwrap().contains("bool"));
    assert_eq!(fs::read_dir(&job.out.0).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&job.log.0).unwrap().count(), 0);
}

#[test]
fn failed_gate_is_terminal_even_without_answer_storage() {
    let job = Job::new();
    job.scripts
        .write("prepare.jlt", FIRST.replace("true", "false"));
    let plan = job.call("plan", &["--retain-seconds", "0"], true);
    let go = [
        "--approve-plan",
        plan["planId"].as_str().unwrap(),
        "--retain-seconds",
        "0",
    ];
    job.call("run", &go, false);
    assert_eq!(job.receipt()["status"], "failed");
    assert_eq!(job.receipt()["next"], "reconcile");
    fs::remove_file(job.out.0.join("first.txt")).unwrap();
    job.call("resume", &go, false);
    assert_eq!(fs::read_dir(&job.out.0).unwrap().count(), 0);
}
