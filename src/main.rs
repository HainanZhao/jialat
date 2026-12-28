mod adapters;
mod check;
mod filter;
mod jit;
mod rows;
mod runtime;
mod syntax;
mod system;
mod toolkit;

use anyhow::{bail, ensure, Context, Result};
use cap_std::{ambient_authority, fs::Dir};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    process::ExitCode,
};

const HELP: &str = r#"JIALAT 0.2 — typed tasks, system toolkit and numeric JIT
  jialat info
  jialat inspect FILE
  jialat run FILE [--args JSON] [--root DIR] [--allow read,search,files]
  jialat eval EXPR [--root DIR] [--allow read,search,files]

Pass - as FILE, EXPR or --args to read one input from stdin.
--root grants read-only workspace access. --allow narrows that grant.
--write-root DIR grants creation of new JSON files.
--os enables local telemetry [--os-root DIR] [--temperature-file PATH].
--cron-program PATH enables planning [--install-cron SCHEDULE --crontab PATH].
--ssh-client PATH --ssh-host ALIAS grants remote system info.
Outputs are JSON. An error is written to stderr and exits with status 1."#;
fn execute(phase: &mut &'static str) -> Result<Option<Value>> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_default();
    match cmd.as_str() {
        "" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(None);
        }
        "--version" => {
            println!("jialat {}", env!("CARGO_PKG_VERSION"));
            return Ok(None);
        }
        "info" => {
            ensure!(args.next().is_none(), "info accepts no arguments");
            return Ok(Some(system::info()?));
        }
        "run" | "eval" | "inspect" => {}
        _ => bail!("unknown command '{cmd}'"),
    }
    let source = args.next().context("missing source")?;
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        ensure!(cmd != "inspect", "inspect only accepts a source");
        let value = match key.as_str() {
            "--os" => String::new(),
            "--install-cron" | "--args" | "--allow" | "--root" | "--write-root" | "--os-root"
            | "--temperature-file" | "--cron-program" | "--crontab" | "--ssh-client"
            | "--ssh-host" => args
                .next()
                .filter(|v| !v.starts_with("--"))
                .with_context(|| format!("missing value for {key}"))?,
            _ => bail!("unknown option {key}"),
        };
        ensure!(
            opts.insert(key.clone(), value).is_none(),
            "duplicate option {key}"
        );
    }
    let mut inputs = opts.remove("--args");
    ensure!(
        source != "-" || inputs.as_deref() != Some("-"),
        "only one input may use stdin"
    );
    *phase = "source";
    let inline = cmd == "eval";
    let mut src = String::new();
    if source == "-" {
        std::io::stdin().take(262145).read_to_string(&mut src)?;
    } else if inline {
        src = source
    } else {
        std::fs::File::open(&source)
            .with_context(|| format!("open {source}"))?
            .take(262145)
            .read_to_string(&mut src)?;
    }
    *phase = "parse";
    let mut items = syntax::parse(&src, inline)?;
    *phase = "check";
    check::builtins(&mut items.records)?;
    let (entry, result, contract) = check::check(&items, inline)?;
    if cmd == "inspect" {
        let script = entry.name == "$script";
        let needs: BTreeMap<_, _> = entry
            .needs
            .iter()
            .filter(|(name, _)| !script || contract.uses.contains_key(*name))
            .collect();
        let params: BTreeMap<_, _> = entry.params.iter().map(|(n, t)| (n, t.name())).collect();
        return Ok(Some(
            json!({"entry":entry.name,"kind":if script{"script"}else if entry.task{"task"}else{"function"},
            "inputs":params,"returns":result.name(),"defaults":entry.defaults,"needs":needs,"uses":contract.uses,
            "throws":contract.errors,"kernels":contract.kernels}),
        ));
    }
    *phase = "arguments";
    if inputs.as_deref() == Some("-") {
        let mut text = String::new();
        std::io::stdin()
            .take(16 * 1024 * 1024 + 1)
            .read_to_string(&mut text)?;
        ensure!(
            text.len() <= 16 * 1024 * 1024,
            "argument JSON exceeds 16 MiB"
        );
        inputs = Some(text);
    }
    let data = runtime::arguments(&items, entry, inputs.as_deref().unwrap_or("{}"))?;
    *phase = "authorize";
    let get = |k: &str| opts.get(k).map(String::as_str);
    let require = |k: &str| get(k).with_context(|| format!("missing grant {k}"));
    let methods = get("--allow")
        .unwrap_or("read,search,files")
        .split(',')
        .collect::<Vec<_>>();
    ensure!(
        methods
            .iter()
            .all(|m| matches!(*m, "read" | "search" | "files")),
        "unknown method in --allow"
    );
    let mut grants = runtime::Grants::default();
    for (name, uses) in &contract.uses {
        match entry.needs[name].as_str() {
            "ReadDir" => {
                for method in uses {
                    ensure!(
                        methods.contains(&method.as_str()),
                        "denied method '{method}'"
                    );
                }
                grants.root = Some(Dir::open_ambient_dir(
                    require("--root")?,
                    ambient_authority(),
                )?);
            }
            "WriteDir" => {
                grants.output = Some(Dir::open_ambient_dir(
                    require("--write-root")?,
                    ambient_authority(),
                )?)
            }
            "OS" => {
                require("--os")?;
                grants.disk = get("--os-root").unwrap_or(".").into();
                grants.sensor = get("--temperature-file").map(String::from);
            }
            "Cron" => {
                grants.job = require("--cron-program")?.into();
                adapters::check_job(&grants.job)?;
                if uses.contains("install") {
                    ensure!(cfg!(unix), "cron install requires Unix");
                    grants.approved = require("--install-cron")?.into();
                    adapters::executable(&grants.job)?;
                    grants.crontab = require("--crontab")?.into();
                    adapters::executable(&grants.crontab)?;
                }
            }
            "SSH" => {
                grants.ssh = require("--ssh-client")?.into();
                grants.alias = require("--ssh-host")?.into();
                adapters::check_alias(&grants.alias)?;
                adapters::executable(&grants.ssh)?;
            }
            _ => unreachable!(),
        }
    }
    *phase = "execute";
    let value = runtime::run(&items, &contract, entry, data, grants, result)?;
    Ok(Some(value))
}

fn main() -> ExitCode {
    let mut phase = "cli";
    let outcome = execute(&mut phase).and_then(|result| {
        if let Some(value) = result {
            phase = "output";
            let line = serde_json::to_string(&value)?;
            ensure!(line.len() <= 4096, "output exceeds 4096 bytes");
            writeln!(std::io::stdout().lock(), "{line}")?;
        }
        Ok(())
    });
    if let Err(error) = outcome {
        eprintln!("{}", json!({"phase":phase,"error":format!("{error:#}")}));
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
