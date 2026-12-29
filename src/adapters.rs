// Only the CLI host supplies program paths, target and job executable.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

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
    let mut cmd = crate::process::command(path);
    cmd.args(args);
    let response = crate::process::capture_input(cmd, input, 15000, usize::try_from(limit)?)?;
    ensure!(
        !response.timeout,
        "adapter timed out, check state before retrying"
    );
    ensure!(
        response.code == 0,
        "adapter failed with exit code {}",
        response.code
    );
    ensure!(response.complete, "adapter output too large");
    Ok(response.stdout)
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
pub fn remote(client: &str, config: Option<&str>, alias: &str, method: &str) -> Result<Value> {
    let op = match method {
        "info" => "info",
        "disk" => "eval 'os.disk()' --os",
        "memory" => "eval 'os.memory()' --os",
        "uptime" => "eval 'os.uptime()' --os",
        "cpuTemperature" => "eval 'os.cpuTemperature()' --os",
        _ => anyhow::bail!("unknown remote method"),
    };
    let mut args = vec![
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oForwardAgent=no",
        "-oClearAllForwardings=yes",
        "-oConnectTimeout=5",
    ];
    if let Some(path) = config {
        args.extend(["-F", path]);
    }
    args.extend(["--", alias, "jialat", op]);
    let bytes = adapter(client, &args, None, 4096)?;
    Ok(crate::json::parse(&bytes)?)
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
