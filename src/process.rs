// The CLI supplies the entire executable and argument vector. Neither shell
// evaluation nor expansion of paths from a script takes place here.
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn drain(
    mut pipe: impl Read + Send + 'static,
    limit: usize,
) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = vec![];
        pipe.by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        io::copy(&mut pipe, &mut io::sink())?;
        Ok(bytes)
    })
}
pub struct Output {
    pub code: i32,
    pub timeout: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub complete: bool,
}
pub fn capture(cmd: &mut Command, timeout_ms: u64, limit: usize) -> Result<Output> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = drain(child.stdout.take().unwrap(), limit);
    let err = drain(child.stderr.take().unwrap(), limit);
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let code = loop {
        // Keep the group leader unreaped while descendants hold the pipes.
        // That keeps its process group ID from being recycled during cleanup.
        if out.is_finished() && err.is_finished() {
            if let Some(exit) = child.try_wait()? {
                break exit.code().unwrap_or(-1);
            }
        }
        if start.elapsed() >= timeout {
            #[cfg(unix)]
            {
                use rustix::process::{kill_process_group, Pid, Signal};
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
            }
            let _ = child.kill();
            child.wait()?;
            return Ok(Output {
                code: -1,
                timeout: true,
                stdout: vec![],
                stderr: vec![],
                complete: false,
            });
        }
        thread::sleep(Duration::from_millis(3));
    };
    let mut stdout = out.join().ok().context("stdout reader failed")??;
    let mut stderr = err.join().ok().context("stderr reader failed")??;
    let complete = stdout.len() <= limit && stderr.len() <= limit;
    stdout.truncate(limit);
    stderr.truncate(limit);
    Ok(Output {
        code,
        timeout: false,
        stdout,
        stderr,
        complete,
    })
}

#[derive(Default)]
pub struct Tool {
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub timeout_ms: u64,
}
impl Tool {
    pub fn run(&self) -> Result<Value> {
        let output = capture(
            Command::new(&self.executable)
                .args(&self.args)
                .current_dir(&self.cwd),
            self.timeout_ms,
            128 * 1024,
        )?;
        Ok(json!({"exitCode":output.code,"timedOut":output.timeout,
            "stdout":String::from_utf8_lossy(&output.stdout),
            "stderr":String::from_utf8_lossy(&output.stderr),
            "complete":output.complete}))
    }
}
