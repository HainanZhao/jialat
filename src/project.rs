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
        let mut cmd = process::command(&self.program);
        cmd.envs(self.environment.iter().map(|(k, v)| (k, v)));
        cmd.current_dir(&self.cwd).args(&self.args);
        if targets.is_null() {
            ensure!(
                self.targets.is_none(),
                "restricted test grant requires targets"
            );
        } else {
            let files = targets.as_array().context("expected test files")?;
            if files.is_empty() {
                return Ok(json!({"status":"skipped","passed":0,"failed":0,"run":null}));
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

        let result = process::capture(&mut cmd, self.timeout.min(timeout as u64), 128 * 1024)?;
        // Logs stay inside the runner. Only recognized counts and status
        // cross the adapter boundary. Never infer success from exit code alone.
        let counts = if result.complete {
            counts(&result.stdout)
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
        Ok(
            json!({"status":status,"passed":counts.map(|c|c.0),"failed":counts.map(|c|c.1),
            "run":{"exitCode":result.code,"timedOut":result.timeout,"complete":result.complete}}),
        )
    }
}

fn counts(stdout: &[u8]) -> Option<(u32, u32)> {
    if stdout.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        let data = crate::json::parse(stdout).ok()?;
        return Some((
            data["passed"].as_u64()?.try_into().ok()?,
            data["failed"].as_u64()?.try_into().ok()?,
        ));
    }
    let mut passed = None;
    let mut failed = None;
    for line in std::str::from_utf8(stdout).ok()?.lines() {
        for (label, count) in [("# pass ", &mut passed), ("# fail ", &mut failed)] {
            if let Some(raw) = line.strip_prefix(label) {
                if count.is_some() {
                    return None;
                }
                *count = Some(raw.parse().ok()?);
            }
        }
    }
    Some((passed?, failed?))
}
