// The CLI supplies the entire executable and argument vector. Neither shell
// evaluation nor expansion of paths from a script takes place here.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

// Construct every external program with a fresh environment. In particular,
// a script cannot choose which of its host's variables a tool can see.
pub fn command(path: &str) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear();
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd
}

pub type Environment = Vec<(String, OsString)>;
pub fn environment(names: Option<&str>) -> Result<Environment> {
    let mut vars = Environment::new();
    if let Some(names) = names {
        for key in names.split(',') {
            ensure!(
                !key.is_empty()
                    && !key.as_bytes()[0].is_ascii_digit()
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "invalid environment variable name"
            );
            ensure!(
                !vars.iter().any(|(n, _)| n.eq_ignore_ascii_case(key)),
                "duplicate environment variable"
            );
            let value = std::env::var_os(key).context("requested environment variable is unset")?;
            vars.push((key.to_owned(), value));
        }
    }
    Ok(vars)
}

fn drain(
    mut pipe: impl Read + Send + 'static,
    limit: usize,
) -> thread::JoinHandle<io::Result<(Vec<u8>, u64)>> {
    thread::spawn(move || {
        let mut bytes = vec![];
        pipe.by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        let total = bytes.len() as u64 + io::copy(&mut pipe, &mut io::sink())?;
        Ok((bytes, total))
    })
}
pub struct Output {
    pub code: i32,
    pub timeout: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub complete: bool,
    pub(crate) totals: Option<(u64, u64)>,
}
pub fn capture(cmd: Command, timeout_ms: u64, limit: usize) -> Result<Output> {
    capture_input(cmd, None, timeout_ms, limit)
}
pub fn capture_input(
    cmd: Command,
    input: Option<Vec<u8>>,
    timeout_ms: u64,
    limit: usize,
) -> Result<Output> {
    let Some(((writer, out, err), code)) = supervise(
        cmd,
        input.is_some(),
        timeout_ms,
        |stdin, stdout, stderr| {
            let writer = input.map(|input| {
                let mut pipe = stdin.unwrap();
                thread::spawn(move || pipe.write_all(&input))
            });
            let out = drain(stdout, limit);
            let err = drain(stderr, limit);

            (writer, out, err)
        },
        |(writer, out, err)| {
            out.is_finished()
                && err.is_finished()
                && writer.as_ref().is_none_or(|t| t.is_finished())
        },
    )?
    else {
        return Ok(Output {
            code: -1,
            timeout: true,
            stdout: vec![],
            stderr: vec![],
            complete: false,
            totals: None,
        });
    };
    if let Some(writer) = writer {
        writer.join().ok().context("stdin writer failed")??;
    }
    let (mut stdout, stdout_len) = out.join().ok().context("stdout reader failed")??;
    let (mut stderr, stderr_len) = err.join().ok().context("stderr reader failed")??;
    let complete = stdout.len() <= limit && stderr.len() <= limit;
    stdout.truncate(limit);
    stderr.truncate(limit);
    Ok(Output {
        code,
        timeout: false,
        stdout,
        stderr,
        complete,
        totals: Some((stdout_len, stderr_len)),
    })
}

#[derive(Default)]
pub struct Tool {
    pub environment: Environment,
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub timeout_ms: u64,
}
impl Tool {
    pub fn execute(&self) -> Result<Output> {
        let mut cmd = command(&self.executable);
        cmd.envs(self.environment.iter().map(|(k, v)| (k, v)))
            .args(&self.args)
            .current_dir(&self.cwd);
        capture(cmd, self.timeout_ms, 128 * 1024)
    }
    pub fn run(&self) -> Result<Value> {
        let output = self.execute()?;
        // A truncated stream can separate a credential from the label that
        // identifies it. Release neither stream unless both are complete.
        if output.complete {
            if let (Ok(stdout), Ok(stderr)) = (
                String::from_utf8(output.stdout),
                String::from_utf8(output.stderr),
            ) {
                crate::privacy::capture(&stdout, &stderr)?;
                return Ok(json!({"exitCode":output.code,"timedOut":false,
                    "stdout":stdout,"stderr":stderr,"complete":true}));
            }
        }
        // EOF is not guaranteed on timeout. Never invent a byte count or
        // turn an unavailable stream into an ordinary empty string.
        Ok(
            json!({"exitCode":output.code,"timedOut":output.timeout,"complete":false,
            "stdoutOmittedBytes":output.totals.map(|t|t.0),
            "stderrOmittedBytes":output.totals.map(|t|t.1)}),
        )
    }
}

// A framed exchange and a one-shot capture use the same process budget,
// tree supervision and timeout. Keep protocol I/O off the watchdog thread.
pub fn exchange<T: Send + 'static>(
    cmd: Command,
    timeout_ms: u64,
    exchange: impl FnOnce(ChildStdin, ChildStdout) -> Result<T> + Send + 'static,
) -> Result<T> {
    let Some(((worker, _), code)) = supervise(
        cmd,
        true,
        timeout_ms,
        |stdin, stdout, stderr| {
            let err = drain(stderr, 0);
            (thread::spawn(move || exchange(stdin.unwrap(), stdout)), err)
        },
        |(worker, err)| worker.is_finished() && err.is_finished(),
    )?
    else {
        anyhow::bail!("MCP provider timed out");
    };
    let result = worker.join().ok().context("MCP exchange failed")??;
    ensure!(code == 0, "MCP provider exited unsuccessfully");
    Ok(result)
}

fn supervise<T>(
    mut cmd: Command,
    piped: bool,
    timeout_ms: u64,
    start_io: impl FnOnce(Option<ChildStdin>, ChildStdout, ChildStderr) -> T,
    done: impl Fn(&T) -> bool,
) -> Result<Option<(T, i32)>> {
    crate::limits::charge_launch()?;
    cmd.stdin(if piped { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    let (mut child, stdin, stdout, stderr) = {
        use process_wrap::std::{CommandWrap, JobObject, KillOnDrop};
        // The wrapper starts suspended and assigns the job before resume.
        // Closing the last handle also kills the job if this runner exits.
        let mut command = CommandWrap::from(cmd);
        command.wrap(JobObject).wrap(KillOnDrop);
        let mut child = command.spawn()?;
        let pipes = (
            child.stdin().take(),
            child.stdout().take(),
            child.stderr().take(),
        );
        (child, pipes.0, pipes.1, pipes.2)
    };
    #[cfg(not(windows))]
    let (mut child, stdin, stdout, stderr) = {
        #[cfg(unix)]
        let mut child = crate::limits::spawn(&mut cmd)?;
        #[cfg(not(unix))]
        let mut child = cmd.spawn()?;
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        (child, pipes.0, pipes.1, pipes.2)
    };
    let workers = start_io(stdin, stdout.unwrap(), stderr.unwrap());
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let code = loop {
        // Keep the group leader unreaped while descendants hold the pipes.
        // That keeps its process group ID from being recycled during cleanup.
        if done(&workers) {
            #[cfg(unix)]
            let status = crate::limits::poll(&mut child)?;
            #[cfg(not(unix))]
            let status = child.try_wait()?;
            if let Some(exit) = status {
                break exit.code().unwrap_or(-1);
            }
        }
        if start.elapsed() >= timeout {
            #[cfg(unix)]
            crate::limits::kill(&mut child)?;
            #[cfg(not(unix))]
            {
                child.kill()?;
                child.wait()?;
            }
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(3));
    };
    Ok(Some((workers, code)))
}
