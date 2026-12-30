use super::{invoke, json, Workspace};

#[test]
fn git_targets_are_derived_without_invoking_a_client() {
    let root = Workspace::new();
    root.write(".git/marker", "only a fixture");
    let client = env!("CARGO_BIN_EXE_jialat");
    let id = "a".repeat(64);
    let flags = [
        "plan",
        "-",
        "--max-processes",
        "0",
        "--git-client",
        client,
        "--git-root",
        root.path(),
        "--allow",
    ];
    let src = r#"return git.propose("src/a","red","blue",also:[FileEdit {path:"src/b",old:"blue",replacement:"red"}])"#;
    let proposal = invoke(
        &[&flags[..], &["git.propose", "--approve-edit", &id]].concat(),
        src,
        true,
    );
    assert_eq!(
        proposal["targets"]["git.propose"]["paths"],
        json!(["src/a", "src/b"])
    );
    assert!(!proposal.to_string().contains("blue"));
    let receipt = format!("{id}:{}", "b".repeat(40));
    for (key, flag) in [
        ("git.apply", "--apply-edit"),
        ("git.undo", "--undo-edit"),
        ("git.withdraw", "--withdraw-edit"),
    ] {
        let p = invoke(
            &[&flags[..], &[key, flag, &receipt]].concat(),
            &format!("return {key}()"),
            true,
        );
        assert_eq!(p["targets"][key]["dynamic"], key == "git.apply");
        assert!(p["targets"][key]["deleteRef"]
            .as_str()
            .unwrap()
            .ends_with(&id));
    }
}

#[test]
fn external_program_effects_remain_unknown() {
    let args = [
        "plan",
        "-",
        "--tool",
        env!("CARGO_BIN_EXE_jialat"),
        "--allow",
        "tool.run",
        "--max-processes",
        "0",
    ];
    let p = invoke(&args, "return tool.run()", true);
    assert_eq!(
        p["targets"]["tool.run"],
        json!({"dynamic":true,"external":true})
    );
    invoke(
        &[&args[..], &["--require-static-writes"]].concat(),
        "return tool.run()",
        false,
    );
}

#[test]
#[cfg(unix)]
fn cron_target_is_validated_without_installing() {
    let args = [
        "plan",
        "-",
        "--allow",
        "cron.install",
        "--cron-program",
        "/usr/bin/true",
        "--crontab",
        "/usr/bin/true",
        "--install-cron",
        "0 1 * * *",
        "--max-processes",
        "0",
    ];
    let p = invoke(&args, r#"return cron.install("0 1 * * *")"#, true);
    assert_eq!(
        p["targets"]["cron.install"]["approvedSchedule"],
        "0 1 * * *"
    );
    invoke(&args, r#"return cron.install("0 2 * * *")"#, false);
}

#[test]
fn previews_follow_handles_and_parameters_but_never_echo_payloads() {
    let out = Workspace::new();
    let src = r#"
function put(dir: WriteDir, file: string): string throws IOError {
  return try dir.create(file, "private payload")
}
function unused(dir: WriteDir): string throws IOError {
  return try dir.create("dead.txt", "no")
}
task save(name: string = "default.txt") needs sink: WriteDir {
  if false { return try put(sink,"alternate.txt") }
  return try put(sink,name)
}"#;
    let flags = [
        "plan",
        "-",
        "--allow",
        "out.create",
        "--allow-create",
        "--write-root",
        out.path(),
    ];
    let plan = invoke(&flags, src, true);
    assert_eq!(
        plan["targets"]["out.create"],
        json!({"paths":["alternate.txt","default.txt"],"dynamic":false,"mustBeAbsent":true})
    );
    assert!(!plan.to_string().contains("private payload"));
    let other = invoke(
        &[&flags[..], &["--args", r#"{"name":"chosen.txt"}"#]].concat(),
        src,
        true,
    );
    assert_eq!(
        other["targets"]["out.create"]["paths"],
        json!(["alternate.txt", "chosen.txt"])
    );
    assert_eq!(std::fs::read_dir(&out.0).unwrap().count(), 0);
    for path in [".env", "../outside", "key.pem"] {
        invoke(
            &[&flags[..], &["--args", &json!({"name":path}).to_string()]].concat(),
            src,
            false,
        );
    }
}

#[test]
fn dynamic_destinations_are_never_claimed_to_be_static() {
    let out = Workspace::new();
    let opts = [
        "--allow",
        "out.create",
        "--allow-create",
        "--write-root",
        out.path(),
    ];
    let src = r#"let name = "dynamic.txt"
out.create("early.txt","A")
return out.create(name,"B")"#;
    let p = invoke(&[&["plan", "-"][..], &opts].concat(), src, true);
    assert_eq!(p["targets"]["out.create"]["dynamic"], true);
    assert_eq!(p["targets"]["out.create"]["paths"], json!(["early.txt"]));
    invoke(
        &[&["plan", "-", "--require-static-writes"][..], &opts].concat(),
        src,
        false,
    );
    invoke(
        &[&["run", "-", "--require-static-writes"][..], &opts].concat(),
        src,
        false,
    );
    assert!(!out.0.join("early.txt").exists());
}

#[test]
fn direct_runs_can_handle_live_output_conflicts() {
    let out = Workspace::new();
    out.write("taken.txt", "preserved");
    let flags = ["run", "-", "--write-root", out.path(), "--allow-create"];
    let script = r#"if false { out.create("taken.txt", "ignored") }
return out.create("taken.txt", "first") catch error => out.create("fallback.txt", "fallback")"#;
    invoke(&flags, script, true);
    assert_eq!(
        std::fs::read_to_string(out.0.join("taken.txt")).unwrap(),
        "preserved"
    );
    assert_eq!(
        std::fs::read_to_string(out.0.join("fallback.txt")).unwrap(),
        "fallback"
    );
}

#[test]
fn literal_output_names_are_validated_and_approved_plans_check_conflicts() {
    let out = Workspace::new();
    out.write("later.json", "preserved");
    let flags = ["--write-root", out.path(), "--allow-create"];
    let src = r#"function publish(dir:WriteDir, name:string): string throws IOError {
  return try dir.create(name, "second")
}
task save(name:string) needs out:WriteDir {
  try out.create("early.txt", "first")
  return try publish(out, name)
}"#;
    let invalid = invoke(
        &[
            &["run", "-", "--args", r#"{"name":"../invalid.json"}"#][..],
            &flags,
        ]
        .concat(),
        src,
        false,
    );
    assert_eq!(invalid["phase"], "authorize", "{invalid}");
    let err = invoke(
        &[
            &[
                "plan",
                "-",
                "--args",
                r#"{"name":"later.json"}"#,
                "--allow",
                "out.create",
            ][..],
            &flags,
        ]
        .concat(),
        src,
        false,
    );
    assert!(!out.0.join("early.txt").exists(), "{err}");
    assert_eq!(err["phase"], "authorize", "{err}");
    assert_eq!(err["code"], "OUTPUT_EXISTS");
    assert_eq!(err["beforeStep"], true);
    assert_eq!(
        std::fs::read_to_string(out.0.join("later.json")).unwrap(),
        "preserved"
    );
}

#[test]
fn preflight_precedes_program_launch_and_git_validation() {
    let out = Workspace::new();
    out.write("later.json", "preserved");
    let base = [
        "run",
        "-",
        "--write-root",
        out.path(),
        "--max-processes",
        "0",
    ];
    let client = env!("CARGO_BIN_EXE_jialat");
    let error = invoke(
        &[
            &[
                "plan",
                "-",
                "--write-root",
                out.path(),
                "--max-processes",
                "0",
            ],
            &["--allow", "tool.run,out.writeJson", "--tool", client][..],
        ]
        .concat(),
        "let run = tool.run()\nif false { out.writeJson(\"later.json\",1) }\nreturn run.exitCode",
        false,
    );
    assert_eq!(error["phase"], "authorize", "{error}");
    assert_eq!(error["code"], "OUTPUT_EXISTS");
    assert!(error["error"].as_str().unwrap().contains("already exists"));

    let root = Workspace::new();
    root.write(".git/marker", "only a fixture");
    let error = invoke(
        &[
            &base[..],
            &[
                "--allow",
                "out.writeJson,git.withdraw",
                "--git-client",
                client,
                "--git-root",
                root.path(),
                "--withdraw-edit",
                "malformed",
            ],
        ]
        .concat(),
        "out.writeJson(\"early.json\",1)\nreturn git.withdraw()",
        false,
    );
    assert_eq!(error["phase"], "authorize", "{error}");
    assert!(error["error"].as_str().unwrap().contains("receipt"));
    assert!(!out.0.join("early.json").exists());
}

#[test]
fn stale_destination_prevents_an_earlier_write() {
    let out = Workspace::new();
    let opts = [
        "--allow",
        "out.create,out.writeJson",
        "--allow-create",
        "--write-root",
        out.path(),
        "--require-static-writes",
    ];
    let src = "out.create(\"early.txt\",\"ok\")\nreturn out.writeJson(\"later.json\",1)";
    let p = invoke(&[&["plan", "-"][..], &opts].concat(), src, true);
    out.write("later.json", "existing");
    invoke(
        &[
            &["run", "-", "--approve-plan", p["planId"].as_str().unwrap()][..],
            &opts,
        ]
        .concat(),
        src,
        false,
    );
    assert!(!out.0.join("early.txt").exists());
    assert_eq!(
        std::fs::read_to_string(out.0.join("later.json")).unwrap(),
        "existing"
    );
}

#[test]
fn pinned_reads_bind_approved_bytes_and_never_print_contents() {
    let root = Workspace::new();
    let out = Workspace::new();
    root.write("input.txt", "original contents");
    let opts = [
        "--allow",
        "repo.read,out.create,out.copy",
        "--allow-create",
        "--write-root",
        out.path(),
        "--root",
        root.path(),
        "--pin-reads",
    ];
    let src =
        "out.create(\"early.txt\",\"go\")\nreturn out.copy(repo.read(\"input.txt\"),\"copy.txt\")";
    let p = invoke(&[&["plan", "-"][..], &opts].concat(), src, true);
    assert_eq!(p["targets"]["out.copy"]["paths"], json!(["copy.txt"]));
    assert_eq!(p["targets"]["repo.read"]["pinned"], true);
    assert!(!p.to_string().contains("original contents"));
    let args = [
        &["run", "-", "--approve-plan", p["planId"].as_str().unwrap()][..],
        &opts,
    ]
    .concat();
    root.write("input.txt", "modified contents");
    invoke(&args, src, false);
    assert!(!out.0.join("early.txt").exists());
    root.write("input.txt", "original contents");
    assert_eq!(invoke(&args, src, true), "copy.txt");
    assert_eq!(
        std::fs::read_to_string(out.0.join("copy.txt")).unwrap(),
        "original contents"
    );
}

#[test]
fn pin_reads_rejects_unbounded_or_protected_inputs() {
    let ws = Workspace::new();
    let args = [
        "plan",
        "-",
        "--allow",
        "repo.read,repo.files",
        "--root",
        ws.path(),
        "--pin-reads",
    ];
    for src in [
        "return repo.files()",
        "let p = \"file\"\nreturn repo.read(p)",
        "return repo.read(\".env\")",
    ] {
        invoke(&args, src, false);
    }
}
