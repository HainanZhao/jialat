// Only the CLI host supplies program paths, target and job executable.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn executable(path: &str) -> Result<()> {
    let p = Path::new(path);
    ensure!(
        p.is_absolute() && p.is_file(),
        "expected absolute program path"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            p.metadata()?.permissions().mode() & 0o111 != 0,
            "program is not executable"
        );
    }
    #[cfg(windows)]
    ensure!(path.to_ascii_lowercase().ends_with(".exe"), "expected .exe");
    Ok(())
}

fn adapter(path: &str, args: &[&str], input: Option<Vec<u8>>, limit: u64) -> Result<Vec<u8>> {
    let mut child = Command::new(path)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let writer = input.map(|bytes| {
        let mut pipe = child.stdin.take().unwrap();
        thread::spawn(move || pipe.write_all(&bytes))
    });
    let stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = vec![];
        stdout.take(limit + 1).read_to_end(&mut buf)?;
        Ok(buf)
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "adapter exited with {status}");
            if reader.is_finished() && writer.as_ref().is_none_or(|w| w.is_finished()) {
                break;
            }
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("adapter timed out, check state before retrying")
        }
        thread::sleep(Duration::from_millis(10));
    }
    if let Some(w) = writer {
        w.join()
            .map_err(|_| anyhow::anyhow!("adapter writer failed"))??;
    }
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("adapter reader failed"))??;
    ensure!(bytes.len() as u64 <= limit, "adapter output too large");
    Ok(bytes)
}

pub fn check_alias(alias: &str) -> Result<()> {
    ensure!(
        !alias.is_empty()
            && !alias.starts_with('-')
            && alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "invalid SSH host alias"
    );
    Ok(())
}
pub fn remote(client: &str, alias: &str, method: &str) -> Result<Value> {
    let op = match method {
        "info" => "info",
        "disk" => "eval 'os.disk()' --os",
        "memory" => "eval 'os.memory()' --os",
        "uptime" => "eval 'os.uptime()' --os",
        "cpuTemperature" => "eval 'os.cpuTemperature()' --os",
        _ => anyhow::bail!("unknown remote method"),
    };
    let bytes = adapter(
        client,
        &[
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=5",
            "--",
            alias,
            "jialat",
            op,
        ],
        None,
        4096,
    )?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn check_job(program: &str) -> Result<()> {
    ensure!(
        program.starts_with('/')
            && program
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)),
        "expected a simple absolute Unix job path"
    );
    Ok(())
}

fn schedule_entry(schedule: &str, program: &str) -> Result<String> {
    let parts: Vec<_> = schedule.split(' ').collect();
    ensure!(
        parts.len() == 5,
        "expected five single-space-separated cron fields"
    );
    for (part, (low, high)) in parts
        .iter()
        .zip([(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)])
    {
        if *part == "*" {
            continue;
        }
        let step = part.strip_prefix("*/");
        let digits = step.unwrap_or(part);
        ensure!(
            digits.bytes().all(|c| c.is_ascii_digit()) && digits.len() <= 2,
            "invalid cron field {part}"
        );
        let n = digits.parse::<u8>()?;
        ensure!(
            if step.is_some() {
                n >= 1 && n <= high
            } else {
                n >= low && n <= high
            },
            "cron field out of range: {part}"
        );
    }
    Ok(format!("{schedule} {program}"))
}

pub fn cron(program: &str, schedule: &str, install: Option<&str>) -> Result<Value> {
    let entry = schedule_entry(schedule, program)?;
    let mut changed = false;
    if let Some(client) = install {
        let read = || {
            adapter(client, &["-l"], None, 1024 * 1024)
                .context("could not read existing crontab, refusing to replace it")
        };
        let mut table = read()?;
        if !table
            .split(|b| *b == b'\n')
            .any(|line| line == entry.as_bytes())
        {
            ensure!(table == read()?, "crontab changed during installation");
            if !table.is_empty() && !table.ends_with(b"\n") {
                table.push(b'\n');
            }
            table.extend_from_slice(entry.as_bytes());
            table.push(b'\n');
            adapter(client, &["-"], Some(table), 4096)?;
            changed = true;
        }
    }
    Ok(json!({"entry":entry,"installed":install.is_some(),"changed":changed}))
}
