// A run shares limits across all child processes. Budget exhaustion is fatal.
use anyhow::{ensure, Result};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

static LAUNCHES: AtomicUsize = AtomicUsize::new(128);
static MONITOR_MEMORY: AtomicBool = AtomicBool::new(false);
pub fn launches_left() -> usize {
    LAUNCHES.load(Ordering::Relaxed)
}
pub fn restrict_launches(remaining: usize) {
    LAUNCHES.fetch_min(remaining, Ordering::Relaxed);
}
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn peak_bytes() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: the pointer is writable for one rusage. Only read the output
    // on success, when getrusage has initialized the resource statistics.
    let peak = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        (*usage.as_ptr()).ru_maxrss
    };
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    u64::try_from(peak).ok()?.checked_mul(unit)
}

#[cfg(windows)]
fn peak_bytes() -> Option<u64> {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: GetCurrentProcess returns the calling process pseudo-handle.
    let parent = windows_peak(unsafe { GetCurrentProcess() })?;
    parent.checked_add(crate::isolate::windows::worker_peak()?)
}

#[cfg(windows)]
pub(crate) fn windows_peak(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    let mut usage = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: the caller retains the process handle for the entire query.
    // The output buffer is valid for the size supplied to the OS.
    let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut usage, size) };
    (ok != 0).then_some(usage.PeakWorkingSetSize as u64)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn peak_bytes() -> Option<u64> {
    None
}

// The worker can outlive a discovery timeout. Tie permission to send to
// this exact exchange so a late worker cannot use the next call's grant.
enum Call {
    Discovering(Arc<()>),
    Unknown,
    Completed,
}

pub fn discover() -> Arc<()> {
    let ticket = Arc::new(());
    RUN.lock().unwrap().call = Some(Call::Discovering(ticket.clone()));
    ticket
}

pub fn dispatch(ticket: &Arc<()>) -> Result<()> {
    let mut run = RUN.lock().unwrap();
    run.check();
    ensure!(
        matches!(&run.call, Some(Call::Discovering(current)) if Arc::ptr_eq(current, ticket)),
        "expired MCP exchange"
    );
    // A partial write can reach the server. Mark before touching the pipe.
    run.call = Some(Call::Unknown);
    Ok(())
}

pub fn received_reply() {
    RUN.lock().unwrap().call = Some(Call::Completed);
}

// Revoke an unsent request atomically with deciding whether catch is safe.
pub fn cancel_discovery() -> bool {
    let mut run = RUN.lock().unwrap();
    if matches!(run.call, Some(Call::Discovering(_))) {
        run.call = None;
    }
    run.call.is_none()
}

pub fn accept_reply() {
    let mut run = RUN.lock().unwrap();
    run.check();
    run.call = None;
}

pub fn diagnostic(phase: &str, error: &str) -> serde_json::Value {
    RUN.lock().unwrap().diagnostic(phase, error)
}

struct Run {
    call: Option<Call>,
    scratch: Option<std::path::PathBuf>,
    memory: Option<u64>,
    deadline: Option<Instant>,
    operation: &'static str,
    #[cfg(unix)]
    active: Vec<rustix::process::Pid>,
}

static RUN: Mutex<Run> = Mutex::new(Run {
    call: None,
    scratch: None,
    deadline: None,
    memory: None,
    operation: "limit",
    #[cfg(unix)]
    active: Vec::new(),
});

impl Run {
    fn diagnostic(&self, phase: &str, error: &str) -> serde_json::Value {
        use serde_json::json;
        let mut value = json!({"phase": phase, "error": error});
        if let Some(states) = crate::parallel::last() {
            value["parallel"] = states;
        }
        match self.call {
            Some(Call::Unknown) => {
                value["dispatched"] = json!(true);
                value["completion"] = json!("unknown");
                value["error"] = json!(format!(
                    "{error} (MCP completion unknown, check provider before retrying)"
                ));
            }
            Some(Call::Completed) => {
                value["dispatched"] = json!(true);
                value["completion"] = json!("completed");
                value["resultDiscarded"] = json!(true);
            }
            _ => (),
        }
        value
    }

    fn check(&self) {
        if self.deadline.is_some_and(|until| Instant::now() >= until) {
            self.stop("run deadline exceeded");
        }
        if let Some(max) = self.memory {
            match peak_bytes() {
                Some(n) if n <= max => (),
                Some(_) => self.stop("run memory limit exceeded"),
                None => self.stop("peak memory unavailable"),
            }
        }
    }

    fn stop(&self, reason: &str) -> ! {
        #[cfg(windows)]
        crate::isolate::windows::stop();
        // On Windows the job's kill-on-close policy covers runner exit.
        #[cfg(unix)]
        for &group in &self.active {
            use rustix::process::{kill_process_group, Signal};
            let _ = kill_process_group(group, Signal::KILL);
        }
        // A watchdog exit skips Drop, including the snapshot guard.
        if let Some(path) = &self.scratch {
            let _ = std::fs::remove_dir_all(path);
        }
        let error = if self.operation == "limit" {
            reason
        } else {
            "no answer"
        };
        eprintln!("{}", self.diagnostic(self.operation, error));
        std::process::exit(1);
    }
}

pub fn configure(
    cmd: &str,
    deadline: Option<&str>,
    memory: Option<&str>,
    launches: Option<&str>,
) -> Result<()> {
    if let Some(value) = launches {
        LAUNCHES.store(value.parse()?, Ordering::Relaxed);
    }
    let memory = memory
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .and_then(|n| n.checked_mul(1024 * 1024))
                .ok_or_else(|| anyhow::anyhow!("invalid --max-memory-mib"))
        })
        .transpose()?;
    let deadline = deadline
        .map(|value| -> Result<_> {
            let ms: u64 = value.parse()?;
            ensure!((1..=86_400_000).contains(&ms), "invalid --deadline-ms");
            Ok(Instant::now() + Duration::from_millis(ms))
        })
        .transpose()?;
    if memory.is_none() && deadline.is_none() {
        return Ok(());
    }
    {
        let mut run = RUN.lock().unwrap();
        run.deadline = deadline;
        run.memory = memory;
        MONITOR_MEMORY.store(memory.is_some(), Ordering::Relaxed);
        run.operation = match cmd {
            "ask" => "ask",
            "wait" => "wait",
            _ => "limit",
        };
        run.check();
    }
    // A polling check inside the interpreter could not interrupt blocked
    // input or native compilation. Peak RSS retains short-lived spikes.
    std::thread::Builder::new()
        .name("limits".into())
        .spawn(move || loop {
            let remaining = deadline.map_or(Duration::MAX, |until| {
                until.saturating_duration_since(Instant::now())
            });
            let delay = if memory.is_some() {
                remaining.min(Duration::from_millis(1))
            } else {
                remaining
            };
            std::thread::sleep(delay);
            let run = RUN.lock().unwrap();
            if run.memory.is_none() && run.deadline.is_none() {
                break;
            }
            run.check();
        })?;
    Ok(())
}

// Check completed allocations before the next granted operation.
pub fn checkpoint() {
    RUN.lock().unwrap().check();
}

// An allocation-heavy loop can grow faster than the watchdog thread is
// scheduled. Sample the same OS peak on the interpreter thread as well.
#[inline]
pub fn iteration(remaining: usize) {
    if remaining.is_multiple_of(64) && MONITOR_MEMORY.load(Ordering::Relaxed) {
        checkpoint();
    }
}

// Serialize success with expiry before committing the answer to stdout.
pub fn finish() {
    let mut run = RUN.lock().unwrap();
    run.check();
    run.deadline = None;
    run.memory = None;
    MONITOR_MEMORY.store(false, Ordering::Relaxed);
}

// Serialize process-group registration and reaping with the watchdog.
// A reaped PID could otherwise identify an unrelated process.
#[cfg(unix)]
pub fn spawn(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let mut run = RUN.lock().unwrap();
    run.check();
    let child = cmd.process_group(0).spawn()?;
    run.active.push(rustix::process::Pid::from_child(&child));
    Ok(child)
}

#[cfg(unix)]
pub fn poll(child: &mut std::process::Child) -> std::io::Result<Option<std::process::ExitStatus>> {
    let mut run = RUN.lock().unwrap();
    let status = child.try_wait();
    if !matches!(status, Ok(None)) {
        run.active
            .retain(|pid| *pid != rustix::process::Pid::from_child(child));
    }
    status
}

#[cfg(unix)]
pub fn kill(child: &mut std::process::Child) -> std::io::Result<()> {
    use rustix::process::{kill_process_group, Pid, Signal};
    let mut run = RUN.lock().unwrap();
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.kill();
    run.active.retain(|pid| *pid != Pid::from_child(child));
    drop(run);
    child.wait()?;
    Ok(())
}

// The CLI runs one synchronous suite at a time. Register the private
// directory before releasing the watchdog lock, even during export.
pub struct Scratch(std::path::PathBuf);
impl Scratch {
    pub fn new() -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("jialat-verify-{:032x}", crate::toolkit::nonce()?));
        let mut run = RUN.lock().unwrap();
        run.check();
        ensure!(run.scratch.is_none(), "another snapshot is active");
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&path)?;
        run.scratch = Some(path.clone());
        Ok(Self(path))
    }
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn remove(&self) -> std::io::Result<()> {
        let mut run = RUN.lock().unwrap();
        if run.scratch.as_ref() == Some(&self.0) {
            std::fs::remove_dir_all(&self.0)?;
            run.scratch = None;
        }
        Ok(())
    }
    pub fn close(self) -> Result<()> {
        Ok(self.remove()?)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}
