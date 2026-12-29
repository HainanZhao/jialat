//! An approval binds the invocation. The host owns the journal, including
//! its lifetime. Missing completion after a reservation never permits retry.
use crate::{catalog, explain, permissions, privacy, retained, toolkit};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, fs, io::Read, path::Path, rc::Rc};

type Options = BTreeMap<String, String>;
pub type Audit = Rc<RefCell<BTreeMap<String, u64>>>;
pub struct Plan {
    pub id: String,
    pub report: Value,
    journal: Option<Dir>,
    request: Option<String>,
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
        module: Option<Value>,
        grants: &crate::runtime::Grants,
        bytes: usize,
    ) -> Result<Self> {
        let mut options = opts.clone();
        options.remove("--approve-plan");
        let effects: BTreeMap<_, _> = required.iter().map(|k| (k, explain::effect(k))).collect();
        let mut resources = BTreeMap::new();
        let journal = opts.get("--journal").map(|dir| private(dir)).transpose()?;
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
            #[cfg(not(unix))]
            let identity = ();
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
        if let Some(binding) = &grants.mcp {
            resources.insert("--mcp", binding.binding_hash.clone());
            resources.insert("provider", file_digest(Path::new(&binding.program))?);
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
        let runtime = file_digest(&std::env::current_exe()?)?;
        let args = digest(inputs.as_bytes());
        let scope = digest(&serde_json::to_vec(&(
            std::env::current_dir()?,
            options,
            resources,
            module,
        ))?);
        let id = digest(&serde_json::to_vec(&(
            "plan-v1", &runtime, &source, &args, &scope, &effects,
        ))?);
        let number = |key: &str, default: u64| {
            opts.get(key)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(default)
        };
        let report = json!({"planId":id,"sourceHash":source,"argsHash":args,"scopeHash":scope,"runtimeHash":runtime,
            "effects":effects,"journaled":journal.is_some(),"isolated":opts.contains_key("--isolated"),
            "strictPrivacy":privacy::strict(),"limits":{"calls":number("--max-calls",10000),
            "steps":number("--max-steps",1000000),"processes":number("--max-processes",128),
            "outputBytes":bytes,"deadlineMs":opts.get("--deadline-ms").and_then(|v|v.parse::<u64>().ok()),
            "memoryMiB":opts.get("--max-memory-mib").and_then(|v|v.parse::<u64>().ok())}});
        Ok(Self {
            id,
            report,
            journal,
            request,
        })
    }
}

pub struct Session {
    pub bytes: usize,
    pub audit: Option<Audit>,
    journal: Option<(Dir, String)>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            bytes: 4096,
            audit: None,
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
    toolkit::write_bytes(dir, &name(id, suffix), &serde_json::to_vec(data)?)?;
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
        self.audit = Some(Rc::new(RefCell::new(
            required.iter().map(|k| (k.clone(), 0)).collect(),
        )));
        self.journal = Some((root, plan.id));
        Ok(())
    }
    fn record(&mut self, status: &str, phase: &str, answer: Option<(&Value, &str)>) -> Result<()> {
        let Some((root, id)) = self.journal.take() else {
            return Ok(());
        };
        let calls = self.audit.as_ref().unwrap().borrow();
        let value = answer
            .filter(|(v, _)| privacy::external_value(v).is_ok())
            .map(|(v, _)| v);
        let mut receipt = json!({"planId":id,"status":status,"phase":phase,"calls":*calls,
            "next":if value.is_some() {"resume"} else if status=="completed" {"done"} else {"reconcile"},
            "resumable":value.is_some(),"answerHash":answer.map(|(_,s)|digest(s.as_bytes()))});
        if status == "failed" {
            if let Some(outcome) = crate::limits::diagnostic(phase, "").get("completion") {
                receipt["providerCompletion"] = outcome.clone();
            }
        }
        publish(
            &root,
            &id,
            "done",
            &json!({"receipt":receipt,"answer":value}),
        )
        .context("could not confirm completion, do not repeat the operation")
    }
    pub fn complete(&mut self, v: &Value, s: &str) -> Result<()> {
        self.record("completed", "output", Some((v, s)))
    }
    pub fn failed(&mut self, phase: &str) {
        let _ = self.record("failed", phase, None);
    }
}

pub fn note(audit: &Option<Audit>, owner: &str, method: &str) {
    if let Some(audit) = audit {
        if let Some((alias, _)) = catalog::handles().find(|(_, kind)| *kind == owner) {
            if let Some(n) = audit.borrow_mut().get_mut(&format!("{alias}.{method}")) {
                *n += 1;
            }
        }
    }
}

pub fn retrieve(path: &str, key: &str, by_request: bool, resume: bool) -> Result<Value> {
    let dir = private(path)?;
    let read = |id: &str, suffix: &str| -> Result<Value> {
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
        retained::identity(&f.metadata()?, true)?;
        let mut buf = Vec::new();
        f.take(16385).read_to_end(&mut buf)?;
        ensure!(buf.len() <= 16384, "receipt too large");
        Ok(crate::json::parse(&buf)?)
    };
    let claim = if by_request {
        read(&request_hash(key)?, "request")?
    } else {
        read(key, "claim")?
    };
    let id = claim["planId"].as_str().context("missing plan id")?;
    ensure!(
        (by_request || key == id)
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && claim["status"] == "unknown",
        "invalid reservation"
    );
    if !dir.exists(name(id, "done")) {
        ensure!(!resume, "completion unknown, do not repeat");
        return Ok(claim);
    }
    let record = read(id, "done")?;
    let receipt = &record["receipt"];
    ensure!(receipt["planId"] == id, "receipt mismatch");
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
