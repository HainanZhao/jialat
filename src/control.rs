//! An approval binds the invocation. The host owns the journal, including
//! its lifetime. Missing completion after a reservation never permits retry.
#[cfg(not(windows))]
use crate::toolkit;
use crate::{catalog, explain, permissions, privacy, retained};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, fs, io::Read, path::Path, rc::Rc};
mod answers;
pub mod preview;
pub(crate) mod publication;
#[cfg(windows)]
pub(crate) mod windows;
pub mod workflow;

type Options = BTreeMap<String, String>;
pub type Audit = Rc<RefCell<RunAudit>>;

#[derive(Default)]
pub struct RunAudit {
    calls: BTreeMap<String, u64>,
    passed: u64,
    failed_line: Option<usize>,
}
impl RunAudit {
    pub fn check(&mut self, line: usize, passed: bool) {
        if passed {
            self.passed += 1;
        } else {
            self.failed_line = Some(line);
        }
    }
}
pub struct Plan {
    pub id: String,
    pub report: Value,
    journal: Option<Dir>,
    request: Option<String>,
    retention: u64,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn file_digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    ensure!(path.metadata()?.is_file(), "expected regular host input");
    let mut f = fs::File::open(path)?;
    ensure!(f.metadata()?.is_file(), "expected regular host input");
    let mut buf = [0; 32768];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn init(path: &str) -> Result<Value> {
    privacy::path(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    #[cfg(windows)]
    windows::create(path)?;
    private(path)?;
    Ok(json!({"created":true}))
}

#[cfg(windows)]
fn private(path: &str) -> Result<Dir> {
    privacy::path(path)?;
    windows::private(path)
}
#[cfg(not(windows))]
fn private(path: &str) -> Result<Dir> {
    privacy::path(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir(),
        "expected a private journal directory without links"
    );
    let expected = retained::identity(&meta, true)?;
    let dir = Dir::from_std_file(fs::File::open(path)?);
    ensure!(
        expected == retained::identity(&dir.try_clone()?.into_std_file().metadata()?, true)?,
        "journal changed"
    );
    Ok(dir)
}

impl Plan {
    pub fn build(
        src: &str,
        inputs: &str,
        opts: &Options,
        required: &permissions::Policy,
        targets: Value,
        grants: &crate::runtime::Grants,
        bytes: usize,
    ) -> Result<Self> {
        let mut options = opts.clone();
        options.remove("--approve-plan");
        let effects: BTreeMap<_, _> = required.iter().map(|k| (k, explain::effect(k))).collect();
        let mut resources = BTreeMap::new();
        let journal = opts.get("--journal").map(|dir| private(dir)).transpose()?;
        let retention = opts
            .get("--retain-seconds")
            .map(|v| v.parse::<u64>())
            .transpose()?
            .unwrap_or(if journal.is_some() {
                retained::LIFETIME
            } else {
                0
            });
        ensure!(
            retention <= retained::LIFETIME,
            "--retain-seconds must be 0 to 28800"
        );
        let journal_path = opts.get("--journal").map(fs::canonicalize).transpose()?;
        let request = opts
            .get("--request-id")
            .map(|s| request_hash(s))
            .transpose()?;
        if required.iter().any(|k| k.starts_with("tool.")) {
            options
                .entry("--tool-cwd".into())
                .or_insert_with(|| ".".into());
        }
        for key in [
            "--root",
            "--write-root",
            "--tool-cwd",
            "--git-root",
            "--project-root",
            "--os-root",
            "--result-store",
            "--journal",
        ] {
            let Some(path) = options.get(key) else {
                continue;
            };
            let path = fs::canonicalize(path)?;
            if let Some(dir) = journal_path.as_ref().filter(|_| key != "--journal") {
                ensure!(
                    !dir.starts_with(&path) && !path.starts_with(dir),
                    "journal must be separate from granted roots"
                );
            }
            #[cfg(unix)]
            let identity = retained::identity(&path.metadata()?, false)?;
            #[cfg(unix)]
            if let Some(dir) = match key {
                "--root" => grants.root.as_ref(),
                "--write-root" => grants.output.as_ref(),
                "--journal" => journal.as_ref(),
                _ => None,
            } {
                ensure!(
                    retained::identity(&dir.try_clone()?.into_std_file().metadata()?, false)?
                        == identity,
                    "directory changed during approval"
                );
            }
            #[cfg(windows)]
            let identity = windows::directory_id(
                &path,
                match key {
                    "--root" => grants.root.as_ref(),
                    "--write-root" => grants.output.as_ref(),
                    "--journal" => journal.as_ref(),
                    _ => None,
                },
            )?;
            #[cfg(not(any(unix, windows)))]
            let identity = ();
            if key == "--root" {
                if let Some(bound) = opts.get("registeredRoot") {
                    ensure!(
                        *bound == serde_json::to_string(&identity)?,
                        "MCP workspace changed, reconnect the host"
                    );
                }
            }
            resources.insert(key, digest(&serde_json::to_vec(&(path, identity))?));
        }
        for key in [
            "--tool",
            "--test-program",
            "--git-client",
            "--ssh-client",
            "--ssh-config",
            "--crontab",
        ] {
            if let Some(file) = opts.get(key) {
                resources.insert(key, file_digest(Path::new(file))?);
            }
        }
        if required.contains("cron.install") {
            resources.insert("--cron-program", file_digest(Path::new(&grants.job))?);
        }
        if let Some(web) = &grants.web {
            resources.insert("--web", web.hash.clone());
        }
        if let Some(binding) = &grants.mcp {
            resources.insert("--mcp", binding.binding_hash.clone());
            let programs = binding
                .programs()
                .map(|path| file_digest(Path::new(path)))
                .collect::<Result<Vec<_>>>()?;
            resources.insert("provider", digest(&serde_json::to_vec(&programs)?));
        }
        for key in ["--tool-env", "--test-env"] {
            if let Some(names) = opts.get(key) {
                let mut h = Sha256::new();
                for (k, v) in crate::process::environment(Some(names))? {
                    for item in [k.as_bytes(), v.as_encoded_bytes()] {
                        h.update((item.len() as u64).to_le_bytes());
                        h.update(item);
                    }
                }
                resources.insert(key, format!("{:x}", h.finalize()));
            }
        }
        let source = permissions::fingerprint(src);
        if let Some(files) = &grants.pinned {
            let hashes = files
                .iter()
                .map(|(p, s)| (p, digest(s.as_bytes())))
                .collect::<Vec<_>>();
            resources.insert("pinned", digest(&serde_json::to_vec(&hashes)?));
        }
        let runtime = file_digest(&std::env::current_exe()?)?;
        let args = digest(inputs.as_bytes());
        let scope = digest(&serde_json::to_vec(&(
            std::env::current_dir()?,
            options,
            resources,
            crate::module::current().map(|m| m.info()),
            &targets,
        ))?);
        let id = digest(&serde_json::to_vec(&(
            "plan-v1", &runtime, &source, &args, &scope, &effects,
        ))?);
        let number = |key: &str, default: u64| {
            opts.get(key)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(default)
        };
        let report = json!({"planId":id,"sourceHash":source,"argsHash":args,"scopeHash":scope,"runtimeHash":runtime,"targets":targets,
            "effects":effects,"journaled":journal.is_some(),"retainSeconds":retention,"isolated":opts.contains_key("--isolated"),
            "strictPrivacy":privacy::strict(),"limits":{"calls":number("--max-calls",10000),
            "steps":number("--max-steps",1000000),"processes":number("--max-processes",128),
            "outputBytes":bytes,"deadlineMs":opts.get("--deadline-ms").and_then(|v|v.parse::<u64>().ok()),
            "memoryMiB":opts.get("--max-memory-mib").and_then(|v|v.parse::<u64>().ok())}});
        let mut report = report;
        if !required.is_empty() {
            report["effectContracts"] =
                json!(catalog::effect_contracts(required, grants.mcp.as_ref()));
        }
        if !grants.parallel.is_empty() {
            report["parallel"] = json!(grants.parallel);
            report["limits"]["workers"] = json!(grants.workers.unwrap_or(4));
        } else if required.contains("web.fetchAll") {
            report["limits"]["workers"] = json!(grants.workers.unwrap_or(8));
        }
        Ok(Self {
            id,
            report,
            journal,
            request,
            retention,
        })
    }
}

pub struct Session {
    pub bytes: usize,
    pub audit: Option<Audit>,
    pub budget: Option<workflow::Budget>,
    journal: Option<(Dir, String, u64)>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            bytes: 4096,
            audit: None,
            budget: None,
            journal: None,
        }
    }
}
fn name(id: &str, suffix: &str) -> String {
    format!(".jialat-receipt-{id}.{suffix}")
}
fn request_hash(key: &str) -> Result<String> {
    ensure!(
        !key.is_empty() && key.len() <= 256 && !key.chars().any(char::is_control),
        "expected a request ID of 1 to 256 bytes"
    );
    Ok(digest(key.as_bytes()))
}
fn publish(dir: &Dir, id: &str, suffix: &str, data: &Value) -> Result<()> {
    let target = name(id, suffix);
    let bytes = serde_json::to_vec(data)?;
    // Journal readers require exactly one link. Linking then unlinking the
    // staging name leaves a crash window with two links to the same record.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        use std::io::Write;
        ensure!(
            target
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.')),
            "invalid journal filename"
        );
        toolkit::stage(
            dir,
            |file| file.write_all(&bytes),
            |staging| {
                Ok(renameat_with(
                    dir,
                    staging,
                    dir,
                    target.as_str(),
                    RenameFlags::NOREPLACE,
                )?)
            },
        )?;
    }
    #[cfg(windows)]
    windows::publish(dir, &target, &bytes)?;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    toolkit::write_bytes(dir, &target, &bytes)?;
    #[cfg(not(windows))]
    dir.try_clone()?.into_std_file().sync_all()?;
    Ok(())
}
impl Session {
    pub fn reserve(&mut self, plan: Plan, required: &permissions::Policy) -> Result<()> {
        let root = plan.journal.context("missing journal")?;
        ensure!(
            !root.exists(name(&plan.id, "done")),
            "completed plan, use receipt or resume"
        );
        let claim = json!({"planId":plan.id,"status":"unknown","next":"reconcile","sourceHash":plan.report["sourceHash"]});
        if let Some(request) = plan.request {
            publish(&root, &request, "request", &claim)
                .context("request already reserved or journal unavailable, do not repeat")?;
        }
        publish(&root, &plan.id, "claim", &claim).context(
            "plan already reserved or journal unavailable, inspect receipt before retrying",
        )?;
        self.audit = Some(Rc::new(RefCell::new(RunAudit {
            calls: required.iter().map(|k| (k.clone(), 0)).collect(),
            ..Default::default()
        })));
        self.journal = Some((root, plan.id, plan.retention));
        Ok(())
    }
    fn record(&mut self, phase: &str, result: Completion<'_>) -> Result<()> {
        let Some((root, id, retention)) = self.journal.take() else {
            return Ok(());
        };
        let audit = self.audit.as_ref().unwrap().borrow();
        let completed = !matches!(result, Completion::Failed);
        let status = if completed { "completed" } else { "failed" };
        let mut receipt = json!({"planId":id,"status":status,"phase":phase,"calls":audit.calls,
            "next":if completed {"done"} else {"reconcile"},"resumable":false});
        if audit.passed > 0 || audit.failed_line.is_some() {
            receipt["checks"] = json!({"passed":audit.passed});
            if let Some(line) = audit.failed_line {
                receipt["checks"]["failedLine"] = json!(line);
            }
        }
        if completed {
            if let Some(budget) = &self.budget {
                receipt["remaining"] = budget.remaining();
            }
        }
        // The answer is optional. Even a full cache cannot erase a completed outcome.
        if let Completion::Answer(value, line) = result {
            receipt["answerState"] = match answers::save(&root, &id, retention, value, line) {
                Ok(answers::Outcome::Saved(expiry)) => {
                    receipt["answerExpiresAt"] = json!(expiry);
                    receipt["resumable"] = json!(true);
                    receipt["next"] = json!("resume");
                    json!("saved")
                }
                Ok(answers::Outcome::Omitted(reason)) => json!(reason),
                Err(_) => json!("storageError"),
            };
        }
        if matches!(result, Completion::OutputLimit) {
            receipt["answerState"] = json!("outputLimit");
        }
        if let Some(states) = crate::parallel::last() {
            receipt["lastParallel"] = states;
        }
        if !completed {
            if let Some(outcome) = crate::limits::diagnostic(phase, "").get("completion") {
                receipt["providerCompletion"] = outcome.clone();
            }
        }
        publish(&root, &id, "done", &json!({"receipt":receipt}))
            .context("could not confirm completion, do not repeat the operation")
    }
    pub fn complete(&mut self, v: &Value, s: &str) -> Result<()> {
        self.record("output", Completion::Answer(v, s))
    }
    pub fn output_limited(&mut self) -> Result<()> {
        self.record("output", Completion::OutputLimit)
    }
    pub fn failed(&mut self, phase: &str) {
        let _ = self.record(phase, Completion::Failed);
    }
}

enum Completion<'a> {
    Answer(&'a Value, &'a str),
    OutputLimit,
    Failed,
}

pub fn note(audit: &Option<Audit>, owner: &str, method: &str) {
    if let Some(audit) = audit {
        if let Some((alias, _)) = catalog::handles().find(|(_, kind)| *kind == owner) {
            if let Some(n) = audit
                .borrow_mut()
                .calls
                .get_mut(&format!("{alias}.{method}"))
            {
                *n += 1;
            }
        }
    }
}

pub fn prune(path: &str) -> Result<Value> {
    answers::prune(&private(path)?)
}

fn read(dir: &Dir, id: &str, suffix: &str) -> Result<Value> {
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid plan id"
    );
    let file = name(id, suffix);
    ensure!(
        dir.symlink_metadata(&file)?.is_file(),
        "receipt unavailable"
    );
    let f = dir.open(file)?.into_std();
    #[cfg(not(windows))]
    retained::identity(&f.metadata()?, true)?;
    #[cfg(windows)]
    windows::verify(&f, false)?;
    let mut buf = Vec::new();
    f.take(16385).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 16384, "receipt too large");
    Ok(crate::json::parse(&buf)?)
}

pub fn retrieve(path: &str, key: &str, by_request: bool, resume: bool) -> Result<Value> {
    let dir = private(path)?;
    retrieve_from(&dir, key, by_request, resume)
}

fn retrieve_from(dir: &Dir, key: &str, by_request: bool, resume: bool) -> Result<Value> {
    let claim = if by_request {
        read(dir, &request_hash(key)?, "request")?
    } else {
        read(dir, key, "claim")?
    };
    let id = claim["planId"].as_str().context("missing plan id")?;
    ensure!(
        (by_request || key == id)
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && claim["status"] == "unknown",
        "invalid reservation"
    );
    if claim.get("steps").is_some() {
        return workflow::lookup(dir, &claim, resume);
    }
    if !dir.try_exists(name(id, "done"))? {
        ensure!(!resume, "completion unknown, do not repeat");
        return Ok(claim);
    }
    outcome(dir, id, resume)
}

fn outcome(dir: &Dir, id: &str, resume: bool) -> Result<Value> {
    let record = read(dir, id, "done")?;
    let receipt = &record["receipt"];
    ensure!(receipt["planId"] == id, "receipt mismatch");
    if !record
        .as_object()
        .context("invalid receipt")?
        .contains_key("answer")
    {
        return answers::lookup(dir, id, receipt.clone(), resume);
    }
    // Older inline answers have no expiry and remain readable.
    if !resume {
        return Ok(receipt.clone());
    }
    ensure!(
        receipt["status"] == "completed" && receipt["resumable"] == true,
        "no resumable result"
    );
    let answer = &record["answer"];
    ensure!(
        receipt["answerHash"] == digest(&serde_json::to_vec(answer)?),
        "answer changed"
    );
    privacy::external_value(answer)?;
    Ok(answer.clone())
}
