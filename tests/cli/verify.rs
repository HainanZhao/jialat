use super::{fixture, Workspace};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    process::{Command, Output, Stdio},
};

fn response(out: Output, success: bool) -> Value {
    assert_eq!(
        out.status.code(),
        Some(if success { 0 } else { 1 }),
        "{out:?}"
    );
    if !success {
        assert!(out.stdout.is_empty());
    }
    assert!(!String::from_utf8_lossy(&out.stderr).contains("synthetic"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("synthetic"));
    serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
}

#[test]
fn verify_uses_only_committed_files_and_checks_the_receipt_after_execution() {
    let Some(client) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("git"))
        .find(|p| p.is_absolute() && p.is_file())
    else {
        return;
    };
    let repo = Workspace::new();
    let host = Workspace::new();
    let temp = host.0.join("scratch space");
    fs::create_dir(&temp).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new(&client)
            .current_dir(&repo.0)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    let id = "b".repeat(64);
    let reference = format!("refs/jialat/edits/{id}");
    let snapshot = || {
        git(&["add", "-f", "."]);
        git(&["commit", "-qm", "snapshot"]);
        let commit = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", &reference, &commit]);
        format!("{id}:{commit}")
    };
    repo.write("dir/π file", b"tracked\r\n");
    repo.write("runner", b"unused");
    fs::set_permissions(repo.0.join("runner"), fs::Permissions::from_mode(0o755)).unwrap();
    repo.write(".gitattributes", "dir/** export-ignore\n");
    let receipt = snapshot();
    repo.write("dir/π file", "dirty");
    repo.write("untracked", "extra");
    let program = fixture(
        &host,
        r#"set -eu
        test ! -e .git && test ! -e untracked && test -x runner || exit 8
        test "$(/bin/cat 'dir/π file')" = "$(printf 'tracked\r')" || exit 9
        echo password=synthetic >&2
        echo '{"passed":2,"failed":0}'
        echo started > "$0.started"
        echo 'changed' > 'dir/π file'
        case "$1" in
          delay) exec /bin/sleep 8;;
          wait) while test ! -e "$0.ready"; do /bin/sleep .02; done;;
        esac"#,
    );
    let start = host.0.join("client.started");
    let launch = |token: &str, args: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jialat"));
        cmd.env("TMPDIR", &temp)
            .env("PATH", "")
            .args([
                "examples/verify.jlt",
                "--require-permissions",
                "--allow",
                "project.verify",
                "--git-client",
                client.to_str().unwrap(),
                "--git-root",
                repo.path(),
                "--test-program",
                &program,
                "--test-args",
                args,
                "--test-proposal",
                token,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };
    let clean = || assert_eq!(fs::read_dir(&temp).unwrap().count(), 0);
    for option in ["--project-root", "--test-files"] {
        let out = launch(&receipt, r#"["run"]"#)
            .args([option, "."])
            .output()
            .unwrap();
        assert_eq!(response(out, false)["phase"], "authorize");
    }
    assert!(!start.exists());
    let result = response(launch(&receipt, r#"["run"]"#).output().unwrap(), true);
    assert_eq!(result["scoped"], false);
    assert_eq!(result["files"], 3);
    assert_eq!(result["tests"]["status"], "passed");
    assert_eq!(result["tests"]["passed"], 2);
    assert_eq!(result["commit"], git(&["rev-parse", "HEAD"]));
    assert_eq!(
        fs::read_to_string(repo.0.join("dir/π file")).unwrap(),
        "dirty"
    );
    clean();
    let out = launch(&receipt, r#"["delay"]"#)
        .args(["--timeout-ms", "150"])
        .output()
        .unwrap();
    assert_eq!(response(out, true)["tests"]["status"], "timeout");
    clean();
    let out = launch(&receipt, r#"["delay"]"#)
        .args(["--deadline-ms", "1200"])
        .output()
        .unwrap();
    assert_eq!(response(out, false)["phase"], "limit");
    clean();
    fs::remove_file(&start).unwrap();
    let child = launch(&receipt, r#"["wait"]"#)
        .args(["--deadline-ms", "15000"])
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if start.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(start.exists());
    assert!(fs::read_dir(&temp).unwrap().next().is_some());
    git(&["update-ref", "-d", &reference]);
    host.write("client.ready", "");
    assert!(response(child.wait_with_output().unwrap(), false)["error"]
        .as_str()
        .unwrap()
        .contains("proposal unavailable"));
    clean();
    fs::remove_file(start.clone()).unwrap();
    repo.write("sensitive", "password=synthetic");
    let bad = snapshot();
    for (value, phase) in [(&receipt, "execute"), (&bad, "privacy")] {
        let out = launch(value, r#"["run"]"#).output().unwrap();
        assert_eq!(response(out, false)["phase"], phase);
        clean();
    }
    // A separate draft changes one safe file. An unrelated credential
    // fixture stays committed but must remain outside the selected tree.
    repo.write("dir/π file", b"tracked\r\n");
    let current = snapshot();
    for (inputs, reason) in [
        (r#"["runner"]"#, "must include"),
        (r#"["dir","missing"]"#, "missing test input"),
        (r#"["dir","sensitive"]"#, "sensitive data blocked"),
    ] {
        let out = launch(&current, r#"["run"]"#)
            .args(["--test-inputs", inputs])
            .output()
            .unwrap();
        assert!(response(out, false)["error"]
            .as_str()
            .unwrap()
            .contains(reason));
        clean();
    }
    assert!(!start.exists());
    let out = launch(&current, r#"["run"]"#)
        .args(["--test-inputs", r#"["dir","runner"]"#])
        .output()
        .unwrap();
    let scoped = response(out, true);
    assert_eq!(scoped["tests"]["status"], "passed");
    assert_eq!(scoped["files"], 2);
    assert_eq!(scoped["scoped"], true);
    clean();
    fs::remove_file(&start).unwrap();
    fs::remove_file(repo.0.join("sensitive")).unwrap();
    symlink("runner", repo.0.join("link")).unwrap();
    let out = launch(&snapshot(), r#"["run"]"#).output().unwrap();
    assert!(response(out, false)["error"]
        .as_str()
        .unwrap()
        .contains("regular files"));
    assert!(!start.exists());
    clean();
}
