mod adapters;
mod catalog;
mod check;
mod control;
mod diagnostic;
mod explain;
mod filter;
mod git;
mod interop;
mod isolate;
mod jit;
mod json;
mod limits;
mod logs;
mod loops;
mod mcp;
mod module;
mod parallel;
mod permissions;
mod privacy;
mod process;
mod project;
mod retained;
mod rows;
mod runtime;
mod schema;
mod server;
mod syntax;
mod system;
mod toolkit;
mod view;

use anyhow::{bail, ensure, Context, Result};
use cap_std::{ambient_authority, fs::Dir};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{IsTerminal, Read, Write},
    process::ExitCode,
};

const HELP: &str = r#"JIALAT 0.2 — typed tasks, system toolkit and numeric JIT
  jialat tools --index [HANDLE,...]    list method names only
  jialat tools --index --allow LIST    show only granted methods and pure operations
  jialat mcp --root DIR --allow LIST [limits]   serve isolated reads over stdio
  jialat mcp import ROUTES.json   discover a typed contract from trusted stdio providers
  jialat tools [HANDLE[.METHOD],...]   use a type name for its fields
  jialat plan FILE --allow LIST [--journal DIR] [run options]
  jialat journal init DIR              create a new private journal directory
  jialat workflow plan|run|resume FILE FILE ... --journal DIR --request-id NAME --allow LIST
  Use --one with workflow run or workflow resume to pause after one step.
  jialat receipt ID --journal DIR      read outcome and tool call counts
  jialat resume ID --journal DIR       retrieve a saved answer without execution
  jialat prune --journal DIR           delete expired answers, keep reservations
  Use --request-id NAME in place of ID to recover by the host's request key.
  jialat info
  jialat schema FILE [--require-permissions] [--allow LIST]
  jialat wait PATH --root DIR [--contains TEXT | --min-bytes N] [--wait-ms N] [--allow LIST]
  jialat ask FILE --allow LIST [--root DIR] [--reviewed sha256:HEX] [--args JSON]
  jialat explain FILE [--module FILE]   what a script can do, in plain words
  jialat inspect FILE [--require-permissions] [--allow LIST]
  jialat FILE.jlt [--args JSON] [--root DIR] [--allow repo.files,repo.search]
  jialat run FILE [same options]
  jialat eval EXPR [--root DIR] [--allow repo.files,repo.search]

--module FILE loads a typed module for tools, inspect, schema, eval or a script.
--mcp FILE binds an approved local provider. Requires explicit --allow.
--web FILE binds HTTP GET route names to host-selected URLs. Requires --allow.
--imports DIR resolves source imports under one trusted library directory.
stdin.json<T>() decodes piped data. Use a saved script or eval with --allow stdin.text.
Pass - as FILE, EXPR or --args to read one input from stdin.
--root grants read-only workspace access. --allow limits all toolkit handles.
--allow none permits only pure computation. --require-permissions requires an exact header.
--reviewed sha256:HEX pins the source bytes returned by inspect.
--approve-plan ID pins source, arguments, host options and the approved scope.
--pin-reads binds approval to a bounded snapshot of static repo.read inputs.
--require-static-writes refuses unknown destinations and checks new output names.
--journal DIR reserves an approved invocation in a private directory.
--retain-seconds N saves eligible answers for up to 28800 seconds (0 for receipts only).
--isolated requires --allow and confines execution to pure code and repository reads.
--max-output-bytes N caps the encoded answer (1 to 4096 bytes).
--write-root DIR grants new JSON files. Add --allow-create for other new text files.
--git-client PATH --git-root DIR grants Git inspection.
Git edits require explicit --allow. Use git.plan before --approve-edit ID
for git.propose. Use --withdraw-edit RECEIPT for git.withdraw.
--apply-edit RECEIPT promotes a draft to a new branch with git.apply.
--undo-edit RECEIPT removes an unchanged, inactive JIALAT branch with git.undo.
--tool PATH [--tool-args JSON_ARRAY] [--tool-env NAMES] [--tool-cwd DIR] [--timeout-ms N] grants a fixed program.
tool.capture and output.read require explicit --allow, --tool-cwd DIR,
  --result-store DIR --result-session ID --result-scope ID (experimental).
  output.read also requires --read-result REF and no program grant.
--test-program PATH --project-root DIR [--test-args JSON_ARRAY] [--test-env NAMES] [--test-files GLOB] grants tests.
--test-proposal RECEIPT grants project.verify with --allow project.verify,
  --test-program, --git-client and --git-root. Uses a temporary snapshot.
  --test-inputs JSON_ARRAY restricts its files and directories.
--wait-ms N limits workspace waits across the run (default 30000, maximum 600000).
--deadline-ms N bounds elapsed run time, including source and argument reads.
--max-memory-mib N stops runs over a peak resident memory threshold (macOS, Linux, Windows).
--max-calls N caps granted methods (default 10000).
--max-workers N caps concurrent reads (1 to 8, default 4 for parallel blocks).
--parallel-allow LIST permits concurrent use of host-declared MCP reads.
--max-processes N caps external launches (default 128).
--max-steps N limits loop iterations and helper calls (default 1000000).
--compact renders repeated records as a table.
--exact returns a complete JSON value or fails the output budget.
--strict-privacy blocks all sensitive labels, including code declarations.
--os enables local telemetry [--os-root DIR] [--temperature-file PATH].
CPU temperature, SSH queries and cron operations are experimental.
--cron-program PATH enables planning [--install-cron SCHEDULE --crontab PATH].
--ssh-client PATH --ssh-host ALIAS [--ssh-config PATH] grants remote system info.
wait is silent and exits 0 when ready, 2 on timeout, 1 on error.
Other results are JSON. An error is written to stderr and exits with status 1."#;
fn wait_ms(opts: &BTreeMap<String, String>) -> Result<u64> {
    let ms = opts
        .get("--wait-ms")
        .map_or("30000", String::as_str)
        .parse()?;
    ensure!((1..=600000).contains(&ms), "invalid --wait-ms");
    Ok(ms)
}

// A shell or agent can consume readiness as an exit status. This entry
// point accepts no program text and uses the same grants as a script.
fn wait_command(path: &str, opts: &BTreeMap<String, String>) -> Result<bool> {
    let (permission, condition) = match (opts.get("--contains"), opts.get("--min-bytes")) {
        (Some(_), Some(_)) => bail!("conflicting conditions"),
        (Some(marker), None) => ("repo.waitText", toolkit::Wait::Text(marker)),
        (None, min) => (
            "repo.waitFile",
            toolkit::Wait::File(min.map_or("0", String::as_str).parse()?),
        ),
    };
    permissions::check_host(
        opts.get("--allow").map(String::as_str),
        &[permission.to_owned()].into(),
    )?;
    let ms = wait_ms(opts)?;
    let root = opts.get("--root").context("missing --root")?;
    privacy::path(root)?;
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    toolkit::wait(
        &dir,
        path,
        condition,
        std::time::Instant::now() + std::time::Duration::from_millis(ms),
    )
}

fn execute(phase: &mut &'static str, session: &mut control::Session) -> Result<Option<Value>> {
    let mut args = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| anyhow::anyhow!("arguments must be UTF-8"))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter();
    let first = args.next().unwrap_or_default();
    let mut steps = Vec::new();
    let (cmd, source) = match first.as_str() {
        "" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(None);
        }
        "--version" => {
            println!("jialat {}", env!("CARGO_PKG_VERSION"));
            return Ok(None);
        }
        "mcp" => {
            if let [verb, path] = args.as_slice() {
                if verb == "import" {
                    *phase = "module";
                    session.bytes = 65535;
                    return Ok(Some(mcp::import(path)?));
                }
            }
            server::serve(&args.collect::<Vec<_>>())?;
            return Ok(None);
        }
        "workflow" => {
            let action = args
                .next()
                .context("expected workflow plan, run or resume")?;
            while args
                .as_slice()
                .first()
                .is_some_and(|s| !s.starts_with("--"))
            {
                steps.push(args.next().unwrap());
            }
            ("workflow", action)
        }
        "journal" => {
            let rest: Vec<_> = args.collect();
            let [verb, path] = rest.as_slice() else {
                bail!("expected journal init DIR")
            };
            ensure!(verb == "init", "expected journal init DIR");
            return Ok(Some(control::init(path)?));
        }
        "prune" => {
            let rest: Vec<_> = args.collect();
            let [flag, path] = rest.as_slice() else {
                bail!("expected --journal DIR")
            };
            ensure!(flag == "--journal", "expected --journal DIR");
            return Ok(Some(control::prune(path)?));
        }
        "receipt" | "resume" => {
            let rest: Vec<_> = args.collect();
            let (id, path, by_request) = match rest.as_slice() {
                [id, flag, path] if flag == "--journal" => (id, path, false),
                [key, id, flag, path] if key == "--request-id" && flag == "--journal" => {
                    (id, path, true)
                }
                _ => bail!("expected ID or --request-id NAME followed by --journal DIR"),
            };
            return Ok(Some(control::retrieve(
                path,
                id,
                by_request,
                first == "resume",
            )?));
        }
        "tools" => {
            let rest: Vec<_> = args.collect();
            let index = rest.first().is_some_and(|s| s == "--index");
            let (filter, rest) = match &rest[usize::from(index)..] {
                [query, tail @ ..] if !query.starts_with("--") => (Some(query.as_str()), tail),
                other => (None, other),
            };
            return Ok(Some(match rest {
                [] if index => catalog::index(filter)?,
                [flag, allow] if index && filter.is_none() && flag == "--allow" => {
                    catalog::granted(allow)?
                }
                [] => catalog::discover(filter)?,
                [flag, path] if flag == "--module" && index => {
                    let m = module::load(path)?;
                    let data = m.discover(filter)?;
                    let names = data["methods"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .map(|key| key.split_once('.').unwrap().1)
                        .collect::<Vec<_>>();
                    json!({(m.alias.as_str()):names.join(" ")})
                }
                [flag, path] if flag == "--module" => module::load(path)?.discover(filter)?,
                _ => bail!("expected tools [query] [--module FILE]"),
            }));
        }
        "info" => {
            ensure!(args.next().is_none(), "info accepts no arguments");
            return Ok(Some(system::info()?));
        }
        cmd @ ("run" | "eval" | "plan" | "explain" | "inspect" | "ask" | "schema" | "wait") => {
            (cmd, args.next().context("missing source")?)
        }
        path if path.ends_with(".jlt") && !path.starts_with('-') => ("run", first),
        _ => bail!("unknown command '{first}'"),
    };
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        if key == "--strict-privacy" {
            ensure!(
                opts.insert(key, String::new()).is_none(),
                "duplicate option --strict-privacy"
            );
            privacy::strict_mode();
            continue;
        }
        ensure!(
            !matches!(cmd, "explain" | "inspect" | "schema")
                || matches!(
                    key.as_str(),
                    "--module"
                        | "--imports"
                        | "--require-permissions"
                        | "--allow"
                        | "--deadline-ms"
                        | "--max-memory-mib"
                )
                || (cmd == "schema" && matches!(key.as_str(), "--compact" | "--exact")),
            "invalid {cmd} option {key}"
        );
        ensure!(
            cmd != "ask"
                || matches!(
                    key.as_str(),
                    "--deadline-ms"
                        | "--max-memory-mib"
                        | "--max-calls"
                        | "--wait-ms"
                        | "--max-steps"
                        | "--args"
                        | "--reviewed"
                        | "--allow"
                        | "--root"
                ),
            "invalid ask option"
        );
        ensure!(
            cmd != "wait"
                || matches!(
                    key.as_str(),
                    "--deadline-ms"
                        | "--max-memory-mib"
                        | "--root"
                        | "--min-bytes"
                        | "--contains"
                        | "--wait-ms"
                        | "--allow"
                ),
            "invalid wait option"
        );
        let value = match key.as_str() {
            "--one" if cmd == "workflow" => String::new(),
            "--mcp-request" if matches!(cmd, "plan" | "run") => String::new(),
            "--min-bytes" | "--contains" if cmd == "wait" => args
                .next()
                .filter(|v| !v.starts_with("--"))
                .context("missing wait value")?,
            "--require-permissions"
            | "--os"
            | "--compact"
            | "--exact"
            | "--allow-create"
            | "--isolated"
            | "--pin-reads"
            | "--require-static-writes" => String::new(),
            "--max-workers" | "--parallel-allow" | "--web" | "--imports" | "--approve-plan"
            | "--max-output-bytes" | "--journal" | "--request-id" | "--retain-seconds"
            | "--apply-edit" | "--undo-edit" | "--result-store" | "--result-session"
            | "--result-scope" | "--read-result" | "--module" | "--mcp" | "--approve-edit"
            | "--withdraw-edit" | "--deadline-ms" | "--max-memory-mib" | "--max-calls"
            | "--max-processes" | "--wait-ms" | "--max-steps" | "--tool-env" | "--test-env"
            | "--test-program" | "--test-args" | "--project-root" | "--test-inputs"
            | "--test-proposal" | "--test-files" | "--reviewed" | "--git-client" | "--git-root"
            | "--tool" | "--tool-args" | "--tool-cwd" | "--timeout-ms" | "--install-cron"
            | "--args" | "--allow" | "--root" | "--write-root" | "--os-root"
            | "--temperature-file" | "--cron-program" | "--crontab" | "--ssh-config"
            | "--ssh-client" | "--ssh-host" => args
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
    ensure!(
        !(opts.contains_key("--exact") && opts.contains_key("--compact")),
        "choose --exact or --compact"
    );
    let isolated = opts.contains_key("--isolated");
    if opts.contains_key("--pin-reads") || opts.contains_key("--require-static-writes") {
        ensure!(
            matches!(cmd, "plan" | "workflow")
                || (cmd == "run" && opts.contains_key("--approve-plan")),
            "use plan and --approve-plan for preconditions"
        );
        ensure!(
            !isolated || !opts.contains_key("--pin-reads"),
            "input snapshots cannot be read before OS isolation"
        );
    }
    ensure!(
        !opts.contains_key("--retain-seconds") || opts.contains_key("--journal"),
        "--retain-seconds requires --journal"
    );
    ensure!(
        !opts.contains_key("--request-id") || opts.contains_key("--journal"),
        "--request-id requires --journal"
    );
    if isolated {
        ensure!(opts.contains_key("--allow"), "isolation requires --allow");
        ensure!(
            !opts.contains_key("--module")
                && !opts.contains_key("--mcp")
                && !opts.contains_key("--journal"),
            "isolated execution cannot mount modules or journals"
        );
        for (k, v) in [
            ("--deadline-ms", "30000"),
            ("--max-memory-mib", "256"),
            ("--max-processes", "0"),
        ] {
            opts.entry(k.into()).or_insert_with(|| v.into());
        }
        ensure!(
            opts["--max-processes"] == "0",
            "isolated execution cannot launch processes"
        );
    }
    let bytes = opts
        .get("--max-output-bytes")
        .map_or("4096", String::as_str)
        .parse::<usize>()?;
    ensure!((1..=4096).contains(&bytes), "invalid --max-output-bytes");
    if cmd != "plan" {
        session.bytes = bytes;
    }
    limits::configure(
        cmd,
        opts.get("--deadline-ms").map(String::as_str),
        opts.get("--max-memory-mib").map(String::as_str),
        opts.get("--max-processes").map(String::as_str),
    )?;
    if cmd == "wait" {
        return Ok(Some(Value::Bool(wait_command(&source, &opts)?)));
    }
    *phase = "module";
    if let Some(path) = opts.get("--module") {
        module::load(path)?;
    }
    if cmd == "workflow" {
        return control::workflow::execute(&source, steps, opts, phase, session).map(Some);
    }
    dispatch(cmd, source, opts, bytes, phase, session)
}

// Workflow steps use the same checker, grants and approval path as standalone tasks.
fn dispatch(
    cmd: &str,
    source: String,
    mut opts: BTreeMap<String, String>,
    bytes: usize,
    phase: &mut &'static str,
    session: &mut control::Session,
) -> Result<Option<Value>> {
    let isolated = opts.contains_key("--isolated");
    let mut inputs = opts.remove("--args");
    ensure!(
        source != "-" || inputs.as_deref() != Some("-"),
        "only one input may use stdin"
    );
    let extension = module::current();
    *phase = "source";
    let inline = cmd == "eval";
    let program_source = inline || source == "-" || privacy::is_source(&source);
    let mut src = String::new();
    if opts.contains_key("--mcp-request") {
        ensure!(
            isolated
                && source == "-"
                && inputs.is_none()
                && opts.contains_key("--root")
                && (cmd == "plan" || opts.contains_key("--approve-plan")),
            "invalid MCP child invocation"
        );
        let (program, arguments, identity) = server::input()?;
        src = program;
        inputs = Some(arguments);
        opts.insert("registeredRoot".into(), identity);
    } else if source == "-" {
        std::io::stdin().take(262145).read_to_string(&mut src)?;
    } else if inline {
        src = source.clone()
    } else {
        privacy::path(&source)?;
        std::fs::File::open(&source)
            .with_context(|| format!("open {source}"))?
            .take(262145)
            .read_to_string(&mut src)?;
    }
    if let Some(root) = opts.get("--imports") {
        ensure!(
            !inline && !opts.contains_key("--mcp-request"),
            "imports require a script"
        );
        src = interop::expand(root, &src)?;
    }
    if let Some(expected) = opts.get("--reviewed") {
        ensure!(!inline, "--reviewed requires a saved script or stdin");
        ensure!(
            expected == &permissions::fingerprint(&src),
            "source differs from reviewed script"
        );
    }
    if program_source {
        privacy::file("script.jlt", &src)?;
    } else {
        privacy::external(&src)?;
    }
    *phase = "parse";
    let mut items = syntax::parse(&src, inline)?;
    *phase = "check";
    check::builtins(&mut items.records)?;
    if let Some(m) = extension {
        m.install(&mut items.records)?;
    }
    let (entry, result, contract) = if cmd == "inspect" {
        check::analyze_program(&items, true)?
    } else if cmd == "plan" || opts.contains_key("--approve-plan") || opts.contains_key("--journal")
    {
        check::planned(&items)?
    } else {
        check::check(&items)?
    };
    let required = permissions::required(entry, &contract)?;
    let exact = opts.contains_key("--exact");
    ensure!(
        !exact || !result.contains_search(),
        "--exact requires a value, project a search to its count, summary or selected hits"
    );
    if opts.contains_key("checkpoint") {
        ensure!(
            result == syntax::Ty::Bool,
            "expected bool before checkpoint, got {}. Return true to continue",
            result.name()
        );
    }
    let declared = items.permissions.as_ref();
    permissions::check_header(
        declared,
        &required,
        cmd == "ask" || opts.contains_key("--require-permissions"),
    )?;
    *phase = "authorize";
    permissions::check_host(opts.get("--allow").map(String::as_str), &required)?;
    ensure!(
        !isolated || contract.parallel.is_empty(),
        "parallel blocks require a direct runner"
    );
    ensure!(
        !isolated || required.iter().all(|key| catalog::isolated_read(key)),
        "isolation allows only repository reads"
    );
    if cmd == "ask" {
        ensure!(result == syntax::Ty::Bool, "ask requires a boolean result");
        ensure!(
            opts.contains_key("--allow") && required.iter().all(|name| name.starts_with("repo.")),
            "ask only accepts explicitly approved workspace reads"
        );
    }
    if cmd == "explain" {
        let summary = explain::text(
            &required,
            declared.map_or(0, |keys| keys.difference(&required).count()),
            extension.map(|m| m.alias.as_str()),
            &permissions::fingerprint(&src),
        )?;
        writeln!(std::io::stdout().lock(), "{summary}")?;
        return Ok(None);
    }
    if cmd == "schema" {
        let mut schema = schema::task(
            entry,
            &result,
            &items.records,
            opts.contains_key("--compact"),
            exact,
        );
        schema["sourceHash"] = json!(permissions::fingerprint(&src));
        schema["requiredPermissions"] = json!(required);
        if let Some(m) = extension {
            schema["module"] = m.info();
        }
        return Ok(Some(schema));
    }
    if cmd == "inspect" {
        let script = entry.name == "$script";
        let needs: BTreeMap<_, _> = entry
            .needs
            .iter()
            .filter(|(name, _)| !entry.inferred_handles || contract.uses.contains_key(*name))
            .collect();
        let params: BTreeMap<_, _> = entry.params.iter().map(|(n, t)| (n, t.name())).collect();
        let mut report = json!({"entry":entry.name,"kind":if script{"script"}else if entry.task{"task"}else{"function"},
            "sourceHash":permissions::fingerprint(&src),
            "permissions":{"declared":declared,"required":required,"unused":declared.map(|keys| keys.difference(&required).collect::<Vec<_>>())},
            "inputs":params,"returns":result.name(),"defaults":entry.defaults,"needs":needs,"uses":contract.uses,
            "throws":contract.errors,"kernels":contract.kernels,"interpreted":contract.interpreted});
        if !required.is_empty() {
            report["effectContracts"] = json!(catalog::effect_contracts(&required, None));
        }
        if !contract.ensure_lines.is_empty() {
            report["ensureLines"] = json!(contract.ensure_lines);
        }
        if !contract.parallel.is_empty() {
            report["parallel"] = json!(contract.parallel);
        }
        if !contract.loops.is_empty() {
            report["loops"] = contract.loops.into();
        }
        if let Some(m) = extension {
            report["module"] = m.info();
        }
        return Ok(Some(report));
    }
    *phase = "arguments";
    let piped = required.iter().any(|key| key.starts_with("stdin."));
    if piped {
        ensure!(
            source != "-" && inputs.as_deref() != Some("-") && !opts.contains_key("workflow"),
            "stdin data requires a separate script and arguments"
        );
        ensure!(!std::io::stdin().is_terminal(), "pipe data into stdin");
    }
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
    if let Some(args) = inputs.as_deref() {
        privacy::text(args)?;
    }
    let data = runtime::arguments(&items, entry, inputs.as_deref().unwrap_or("{}"))?;
    let stdin = if piped {
        let text = interop::stdin()?;
        opts.insert("stdinHash".into(), permissions::fingerprint(&text));
        Some(text)
    } else {
        None
    };
    *phase = "authorize";
    let get = |k: &str| opts.get(k).map(String::as_str);
    let require = |k: &str| get(k).with_context(|| format!("missing grant {k}"));
    let max_steps: usize = get("--max-steps").unwrap_or("1000000").parse()?;
    ensure!(max_steps > 0, "--max-steps must be positive");
    let wait_ms = wait_ms(&opts)?;
    let workers = get("--max-workers").map(str::parse::<usize>).transpose()?;
    ensure!(
        workers.is_none_or(|n| (1..=8).contains(&n)),
        "expected 1 to 8 workers"
    );
    let parallel_allow = get("--parallel-allow").unwrap_or("none");
    permissions::check_host(Some(parallel_allow), &Default::default())?;
    for key in &contract.parallel {
        if catalog::by_permission(key).is_none() {
            ensure!(
                parallel_allow.split(',').any(|name| name == key),
                "concurrent MCP call requires --parallel-allow {key}"
            );
        }
    }
    let mut grants = runtime::Grants {
        workers,
        parallel: contract.parallel.clone(),
        stdin,
        wait_ms,
        max_steps,
        calls_left: get("--max-calls").unwrap_or("10000").parse()?,
        answer_only: cmd == "ask",
        exact_output: exact,
        ..Default::default()
    };
    if let Some(m) = extension.filter(|m| {
        required
            .iter()
            .any(|key| key.split_once('.').is_some_and(|(n, _)| n == m.alias))
    }) {
        require("--allow")?;
        if required
            .iter()
            .any(|key| key.split_once('.').is_some_and(|(n, _)| n != m.alias))
        {
            require("--reviewed")?;
        }
        let binding = mcp::Binding::load(
            m,
            require("--mcp")?,
            &required,
            get("--timeout-ms").unwrap_or("30000").parse()?,
        )?;
        for key in &contract.parallel {
            if catalog::by_permission(key).is_none() {
                ensure!(binding.effect(key).is_read(),
                    "concurrent MCP call requires a host binding effect of read or repeatableRead for {key}");
            }
        }
        grants.mcp = Some(binding);
    } else {
        ensure!(get("--mcp").is_none(), "unused --mcp binding");
    }
    let verify = required.contains("project.verify");
    let capture = required.contains("tool.capture");
    let read = required.contains("output.read");
    if capture || read {
        require("--allow")?;
        let store = retained::Store::open(
            require("--result-store")?,
            require("--tool-cwd")?,
            require("--result-session")?,
            require("--result-scope")?,
            if read {
                Some(require("--read-result")?)
            } else {
                None
            },
        )?;
        for key in ["--root", "--write-root", "--git-root", "--project-root"] {
            if let Some(path) = get(key) {
                store.separate(path)?;
            }
        }
        grants.store = Some(store);
    }
    ensure!(
        read || get("--read-result").is_none(),
        "unused --read-result"
    );
    if verify {
        require("--allow")?;
        ensure!(
            !required.contains("project.test")
                && get("--project-root").is_none()
                && get("--test-files").is_none(),
            "proposal verification requires a separate fixed suite"
        );
        if let Some(raw) = get("--test-inputs") {
            grants.test_inputs = git::Inputs::parse(raw)?;
        }
        grants.proposal = Some(require("--test-proposal")?.to_owned());
    } else {
        ensure!(
            get("--test-proposal").is_none() && get("--test-inputs").is_none(),
            "proposal options require project.verify"
        );
    }
    if verify || required.iter().any(|key| key.starts_with("git.")) {
        grants.git.client = require("--git-client")?.into();
        grants.git.root = require("--git-root")?.into();
        adapters::executable(&grants.git.client)?;
        ensure!(
            std::path::Path::new(&grants.git.root).join(".git").exists(),
            "expected Git root"
        );
    }
    for (name, uses) in &contract.uses {
        match entry.needs[name].as_str() {
            "Stdin" => (),
            "Web" => {
                require("--allow")?;
                grants.web = Some(interop::Web::load(
                    require("--web")?,
                    get("--timeout-ms").unwrap_or("30000").parse()?,
                )?);
            }
            "RetainedOutput" => (),
            kind if module::for_kind(kind).is_some() => {}
            "ReadDir" => {
                privacy::path(require("--root")?)?;
                grants.root = Some(Dir::open_ambient_dir(
                    require("--root")?,
                    ambient_authority(),
                )?);
            }
            "Git" => {
                if uses.iter().any(|m| {
                    matches!(
                        m.as_str(),
                        "plan" | "propose" | "withdraw" | "apply" | "undo"
                    )
                }) {
                    require("--allow")?;
                    privacy::path(require("--git-root")?)?;
                }
                if uses.contains("propose") {
                    grants.git.approval = Some(require("--approve-edit")?.into());
                }
                if uses.contains("withdraw") {
                    grants.git.withdrawal = Some(require("--withdraw-edit")?.into());
                }
                if uses.contains("apply") {
                    grants.git.apply_receipt = Some(require("--apply-edit")?.into());
                }
                if uses.contains("undo") {
                    grants.git.undo_receipt = Some(require("--undo-edit")?.into());
                }
            }
            "Project" => {
                grants.project = Some(project::Project::new(
                    require("--test-program")?,
                    process::environment(get("--test-env"))?,
                    get("--test-args").unwrap_or("[]"),
                    if verify {
                        &grants.git.root
                    } else {
                        require("--project-root")?
                    },
                    get("--test-files"),
                    get("--timeout-ms").unwrap_or("120000").parse()?,
                )?);
            }
            "Tool" => {
                grants.tool.executable = require("--tool")?.into();
                adapters::executable(&grants.tool.executable)?;
                grants.tool.environment = process::environment(get("--tool-env"))?;
                grants.tool.args = serde_json::from_str(get("--tool-args").unwrap_or("[]"))?;
                grants.tool.cwd = get("--tool-cwd").unwrap_or(".").into();
                ensure!(
                    std::path::Path::new(&grants.tool.cwd).is_dir(),
                    "missing tool working directory"
                );
                grants.tool.timeout_ms = get("--timeout-ms").unwrap_or("30000").parse()?;
                ensure!(
                    (1..=600000).contains(&grants.tool.timeout_ms),
                    "invalid timeout"
                );
            }
            "WriteDir" => {
                if uses.contains("create") || uses.contains("copy") {
                    require("--allow-create")?;
                }

                privacy::path(require("--write-root")?)?;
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
                if let Some(config) = get("--ssh-config") {
                    let path = std::path::Path::new(config);
                    ensure!(
                        path.is_absolute() && path.symlink_metadata().is_ok_and(|m| m.is_file()),
                        "expected an absolute regular SSH configuration file"
                    );
                    grants.ssh_config = Some(config.into());
                }
            }
            _ => unreachable!(),
        }
    }
    let explicit_plan = cmd == "plan"
        || opts.contains_key("--approve-plan")
        || opts.contains_key("--journal")
        || opts.contains_key("--request-id");
    if explicit_plan {
        ensure!(
            matches!(cmd, "run" | "plan"),
            "plans require a file or stdin"
        );
        require("--allow")?;
    }
    if explicit_plan || required.iter().any(|key| explain::effect(key) != "read") {
        let preview = contract
            .targets
            .prepare(&opts, &required, &data, &mut grants)?;
        let plan = if explicit_plan {
            let mut plan = control::Plan::build(
                &src,
                inputs.as_deref().unwrap_or("{}"),
                &opts,
                &required,
                preview.report,
                &grants,
                bytes,
            )?;
            if !contract.ensure_lines.is_empty() {
                plan.report["ensureLines"] = json!(contract.ensure_lines);
            }
            if cmd == "run" {
                ensure!(
                    require("--approve-plan")? == plan.id,
                    "invocation differs from approved plan"
                );
            }
            Some(plan)
        } else {
            None
        };
        // Approved plans preflight their possible writes. Direct scripts
        // handle conflicts when the relevant operation actually executes.
        // A workflow checks its pending steps together before the first one.
        if explicit_plan && (cmd != "plan" || !opts.contains_key("workflow")) {
            if let Some(dir) = &grants.output {
                // A collision depends on the live filesystem after grants
                // and approval have passed. Preserve the runtime I/O phase.
                if cmd != "plan" {
                    *phase = "execute";
                }
                control::preview::check_absent(dir, preview.outputs.iter())?;
                *phase = "authorize";
            }
        }
        if let Some(plan) = plan {
            if cmd == "plan" {
                ensure!(
                    get("--approve-plan").is_none(),
                    "cannot approve while planning"
                );
                return Ok(Some(plan.report));
            }
            if get("--journal").is_some() {
                session.reserve(plan, &required)?;
                grants.audit = session.audit.clone();
                if let Some(budget) = &session.budget {
                    budget.apply(&mut grants);
                }
            }
        }
    }
    if isolated {
        *phase = "isolate";
        #[cfg(windows)]
        {
            // The host keeps the opened root. The worker gets only the
            // checked program, its data, and two private pipes.
            let task = isolate::broker::Task {
                source: src,
                args: inputs.unwrap_or_else(|| "{}".into()),
                inline,
                strict: privacy::strict(),
                compact: opts.contains_key("--compact"),
                exact,
                calls: grants.calls_left,
                steps: grants.max_steps,
            };
            return isolate::windows::execute(
                task,
                &grants,
                &required,
                result.contains_search(),
                contract.complete_search,
                phase,
            )
            .map(Some);
        }
        #[cfg(not(windows))]
        isolate::enter(grants.root.as_ref(), get("--root"))?;
    }
    if !grants.git.client.is_empty() {
        grants.git.validate()?;
    }
    *phase = "execute";
    let value = runtime::run(
        &items,
        &contract,
        entry,
        data,
        grants,
        result,
        opts.contains_key("--compact"),
    )?;
    Ok(Some(value))
}

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::LibraryLoader::{
            SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
        };
        // SAFETY: constrain subsequent library loads in this process before
        // the broker calls any delay-loaded profile or desktop functions.
        if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
            eprintln!(r#"{{"phase":"startup","error":"cannot restrict Windows library search"}}"#);
            return ExitCode::FAILURE;
        }
    }
    let command = std::env::args_os().nth(1);
    #[cfg(windows)]
    if command.as_deref() == Some(std::ffi::OsStr::new("--internal-isolated-worker")) {
        return if isolate::windows::worker().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let answer_only = command.as_deref() == Some(std::ffi::OsStr::new("ask"));
    let wait_only = command.as_deref() == Some(std::ffi::OsStr::new("wait"));
    let mut phase = "cli";
    let mut session = control::Session::default();
    let outcome = execute(&mut phase, &mut session).and_then(|result| {
        if let Some(value) = result {
            if wait_only {
                return Ok(if value.as_bool().context("expected boolean")? {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(2)
                });
            }
            // The runtime checks its final representation while it still has
            // the invocation's source provenance. CLI metadata has none.
            if phase != "execute" {
                privacy::value(&value)?;
            }
            phase = "output";
            ensure!(!answer_only || value.is_boolean(), "expected boolean");
            let line = match json::bounded(&value, session.bytes) {
                Ok(line) => line,
                Err(error) => {
                    limits::checkpoint();
                    session.output_limited()?;
                    return Err(error);
                }
            };
            // Keep the watchdog active through locks, quota accounting
            // and publication. A reservation survives an interrupted save.
            limits::checkpoint();
            session.complete(&value, &line)?;
            limits::finish();
            writeln!(std::io::stdout().lock(), "{line}")?;
        }
        Ok(ExitCode::SUCCESS)
    });
    if outcome.is_err() {
        limits::checkpoint();
        session.failed(phase);
    }
    limits::finish();
    let error = match outcome {
        Ok(code) => return code,
        Err(error) => error,
    };
    if answer_only || wait_only {
        let operation = if wait_only { "wait" } else { "ask" };
        eprintln!("{}", json!({"phase":operation,"error":"no answer"}));
        return ExitCode::FAILURE;
    }
    let message = format!("{error:#}");
    let blocked = error.downcast_ref::<privacy::Blocked>();
    if blocked.is_some() || privacy::text(&message).is_err() {
        let mut info = limits::diagnostic("privacy", "sensitive data blocked");
        info["category"] = json!(blocked.map_or("sensitiveData", |b| b.category));
        if let Some(path) = blocked.and_then(|b| b.path.as_ref()) {
            info["path"] = json!(path);
            if let Some(line) = blocked.and_then(|b| b.line) {
                info["line"] = json!(line);
            }
        }
        eprintln!("{info}");
    } else {
        let mut diagnostic = limits::diagnostic(phase, &message);
        diagnostic::enrich(&mut diagnostic, phase, &error);
        if phase == "execute" && runtime::explicit_throw(&error) {
            diagnostic["deliberate"] = json!(true);
        }
        let line = json::bounded(&diagnostic, 4096).unwrap_or_else(|_| {
            limits::diagnostic(phase, "diagnostic exceeds 4096 bytes").to_string()
        });
        eprintln!("{line}");
    }
    ExitCode::FAILURE
}

#[cfg(test)]
#[path = "../bench/loops/measure.rs"]
mod loop_bench;

#[cfg(test)]
#[path = "../bench/loops/parity.rs"]
mod loop_parity;
