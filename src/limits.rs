// One CLI invocation runs one script and at most one synchronous child at
// a time. Budget exhaustion is a host decision and cannot be caught by code.
use anyhow::{ensure, Result};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

static LAUNCHES: AtomicUsize = AtomicUsize::new(128);
#[derive(Debug)]
pub struct LaunchLimit;
impl std::fmt::Display for LaunchLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("external process budget exhausted")
    }
}
impl std::error::Error for LaunchLimit {}

pub fn charge_launch() -> Result<()> {
    LAUNCHES
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .map_err(|_| LaunchLimit)?;
    Ok(())
}

struct Run {
    deadline: Option<Instant>,
    operation: &'static str,
    #[cfg(unix)]
    active: Option<rustix::process::Pid>,
}

static RUN: Mutex<Run> = Mutex::new(Run {
    deadline: None,
    operation: "limit",
    #[cfg(unix)]
    active: None,
});

impl Run {
    fn check(&self) {
        if self.deadline.is_some_and(|until| Instant::now() >= until) {
            // On Windows the job's kill-on-close policy covers runner exit.
            #[cfg(unix)]
            if let Some(group) = self.active {
                use rustix::process::{kill_process_group, Signal};
                let _ = kill_process_group(group, Signal::KILL);
            }
            let error = if self.operation == "limit" {
                "run deadline exceeded"
            } else {
                "no answer"
            };
            eprintln!(
                "{}",
                serde_json::json!({"phase":self.operation,"error":error})
            );
            std::process::exit(1);
        }
    }
}

pub fn configure(cmd: &str, deadline: Option<&str>, launches: Option<&str>) -> Result<()> {
    if let Some(value) = launches {
        LAUNCHES.store(value.parse()?, Ordering::Relaxed);
    }
    if let Some(value) = deadline {
        let ms: u64 = value.parse()?;
        ensure!((1..=86_400_000).contains(&ms), "invalid --deadline-ms");
        let until = Instant::now() + Duration::from_millis(ms);
        {
            let mut run = RUN.lock().unwrap();
            run.deadline = Some(until);
            run.operation = match cmd {
                "ask" => "ask",
                "wait" => "wait",
                _ => "limit",
            };
        }
        // A polling check inside the interpreter could not interrupt blocked
        // input or native compilation. The watchdog also covers those paths.
        std::thread::Builder::new()
            .name("deadline".into())
            .spawn(move || {
                std::thread::sleep(until.saturating_duration_since(Instant::now()));
                RUN.lock().unwrap().check();
            })?;
    }
    Ok(())
}

// Serialize success with expiry before committing the answer to stdout.
pub fn finish() {
    let mut run = RUN.lock().unwrap();
    run.check();
    run.deadline = None;
}

// Serialize process-group registration and reaping with the watchdog.
// A reaped PID could otherwise identify an unrelated process.
#[cfg(unix)]
pub fn spawn(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let mut run = RUN.lock().unwrap();
    run.check();
    let child = cmd.process_group(0).spawn()?;
    run.active = Some(rustix::process::Pid::from_child(&child));
    Ok(child)
}

#[cfg(unix)]
pub fn poll(child: &mut std::process::Child) -> std::io::Result<Option<std::process::ExitStatus>> {
    let mut run = RUN.lock().unwrap();
    let status = child.try_wait();
    if !matches!(status, Ok(None)) {
        run.active = None;
    }
    status
}

#[cfg(unix)]
pub fn kill(child: &mut std::process::Child) -> std::io::Result<()> {
    use rustix::process::{kill_process_group, Pid, Signal};
    let mut run = RUN.lock().unwrap();
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.kill();
    run.active = None;
    drop(run);
    child.wait()?;
    Ok(())
}
