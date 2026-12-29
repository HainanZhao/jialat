// A project grant either runs a fixed suite or accepts a bounded list of
// ordinary files. A restricted grant can never fall back to the full suite.
use crate::{adapters, privacy, process, toolkit};
use anyhow::{ensure, Context, Result};
use cap_std::{ambient_authority, fs::Dir};
use globset::GlobMatcher;
use serde_json::{json, Value};

pub struct Project {
    environment: process::Environment,
    program: String,
    args: Vec<String>,
    cwd: std::path::PathBuf,
    root: Dir,
    targets: Option<GlobMatcher>,
    timeout: u64,
}

impl Project {
    pub fn new(
        program: &str,
        environment: process::Environment,
        args: &str,
        cwd: &str,
        pattern: Option<&str>,
        timeout: u64,
    ) -> Result<Self> {
        adapters::executable(program)?;
        ensure!((1..=600000).contains(&timeout), "invalid test timeout");
        privacy::path(cwd)?;
        privacy::text(args)?;
        Ok(Self {
            environment,
            program: program.into(),
            args: serde_json::from_str(args)?,
            cwd: std::path::absolute(cwd)?,
            root: Dir::open_ambient_dir(cwd, ambient_authority())?,
            targets: pattern.map(toolkit::glob).transpose()?,
            timeout,
        })
    }

    pub fn test(&self, targets: &Value, timeout: i64) -> Result<Value> {
        ensure!(timeout > 0, "expected positive timeout");
        let mut cmd = self.command(&self.cwd);
        if targets.is_null() {
            ensure!(
                self.targets.is_none(),
                "restricted test grant requires targets"
            );
        } else {
            let files = targets.as_array().context("expected test files")?;
            if files.is_empty() {
                let mut result = evidence::empty();
                result["status"] = json!("skipped");
                result["passed"] = json!(0);
                result["failed"] = json!(0);
                result["run"] = Value::Null;
                return Ok(result);
            }
            let glob = self
                .targets
                .as_ref()
                .context("targeted tests require --test-files")?;
            ensure!(files.len() <= 512, "too many test targets");
            let mut length = 0;
            for target in files {
                let name = target.as_str().context("expected a test path")?;
                ensure!(
                    !name.contains(['*', '?', '[', ']', '{', '}'])
                        && !name.chars().any(char::is_control)
                        && glob.is_match(name),
                    "unsupported test target"
                );
                ensure!(
                    toolkit::stat(&self.root, name)?["directory"] == false,
                    "expected test file"
                );
                // Some runners strip a leading "./" before spawning a child.
                // An absolute argument keeps a leading dash inside the path.
                let path = self.cwd.join(name);
                length += path.as_os_str().len() + 1;
                ensure!(length <= 16384, "test arguments exceed 16 KiB");
                cmd.arg(path);
            }
        }

        self.run(cmd, timeout)
    }

    fn command(&self, cwd: &std::path::Path) -> std::process::Command {
        let mut cmd = process::command(&self.program);
        cmd.envs(self.environment.iter().map(|(k, v)| (k, v)));
        cmd.current_dir(cwd).args(&self.args);
        cmd
    }

    pub fn verify(
        &self,
        git: &crate::git::Git,
        receipt: &str,
        inputs: &crate::git::Inputs,
        timeout: i64,
    ) -> Result<Value> {
        ensure!(timeout > 0, "expected positive timeout");
        ensure!(
            self.targets.is_none(),
            "verification requires a fixed test command"
        );
        let commit = git.proposal_commit(receipt)?;
        let snapshot = crate::limits::Scratch::new()?;
        let files = git.export(&commit, snapshot.path(), inputs)?;
        git.proposal_commit(receipt)?;
        let result = self.run(self.command(snapshot.path()), timeout);
        snapshot.close()?;
        let tests = result?;
        git.proposal_commit(receipt)?;
        Ok(json!({"commit":commit,"scoped":inputs.scoped(),"files":files,"tests":tests}))
    }

    fn run(&self, cmd: std::process::Command, timeout: i64) -> Result<Value> {
        let cwd = cmd.get_current_dir().unwrap_or(&self.cwd).to_path_buf();
        let result = process::capture(cmd, self.timeout.min(timeout as u64), 128 * 1024)?;
        let counts = if result.complete {
            reports::counts(&result.stdout, &result.stderr)
        } else {
            None
        };
        let status = if result.timeout {
            "timeout"
        } else if result.code != 0 || counts.is_some_and(|(_, failed)| failed > 0) {
            "failed"
        } else if counts.is_some_and(|(passed, _)| passed > 0) {
            "passed"
        } else {
            "unknown"
        };
        let mut report = evidence::describe(&result, counts, status, &cwd);
        report["status"] = json!(status);
        report["passed"] = json!(counts.map(|c| c.0));
        report["failed"] = json!(counts.map(|c| c.1));
        report["run"] =
            json!({"exitCode":result.code,"timedOut":result.timeout,"complete":result.complete});
        Ok(report)
    }
}

mod evidence;
mod reports;
