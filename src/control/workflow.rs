//! A workflow is one immutable ordered list of approved invocations.
//! Only committed receipts advance the cursor. Cached answers are optional.
use super::{digest, name, outcome, private, publish, read, request_hash, Options, Session};
use crate::{dispatch, limits, privacy};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use std::io::Read;
use std::{cell::Cell, rc::Rc};

const MAX: usize = 16;

// Preserve the counters charged by the interpreter and JIT. A checkpoint
// cannot be used to acquire a fresh set of grants or replenish limits.
#[derive(Clone)]
pub struct Budget {
    steps: Rc<Cell<usize>>,
    calls: Rc<Cell<usize>>,
}

impl Budget {
    fn restore(values: &Value) -> Result<Self> {
        let read = |key: &str| -> Result<usize> {
            Ok(usize::try_from(
                values[key].as_u64().context("missing workflow counter")?,
            )?)
        };
        limits::restrict_launches(read("processes")?);
        Ok(Self {
            steps: Rc::new(Cell::new(read("steps")?)),
            calls: Rc::new(Cell::new(read("calls")?)),
        })
    }
    pub fn apply(&self, grants: &mut crate::runtime::Grants) {
        grants.max_steps = grants.max_steps.min(self.steps.get());
        grants.calls_left = grants.calls_left.min(self.calls.get());
        grants.budget = Some(self.clone());
    }
    pub fn update(&self, steps: usize, calls: usize) {
        self.steps.set(steps);
        self.calls.set(calls);
    }
    pub(super) fn remaining(&self) -> Value {
        json!({"steps":self.steps.get(),"calls":self.calls.get(),"processes":limits::launches_left()})
    }
}

fn fingerprint(ids: &Value) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&("workflow-v1", ids))?))
}

fn inputs(raw: Option<String>, n: usize) -> Result<Vec<Value>> {
    let Some(mut raw) = raw else {
        return Ok(vec![json!({}); n]);
    };
    if raw == "-" {
        raw.clear();
        std::io::stdin()
            .take((16 << 20) + 1)
            .read_to_string(&mut raw)?;
    }
    ensure!(raw.len() <= 16 << 20, "workflow arguments exceed 16 MiB");
    privacy::text(&raw)?;
    let Value::Array(values) = crate::json::parse(raw.as_bytes())? else {
        anyhow::bail!("expected an array of {n} argument objects");
    };
    ensure!(
        values.len() == n && values.iter().all(Value::is_object),
        "expected {n} argument objects in step order"
    );
    Ok(values)
}

struct Step {
    file: String,
    opts: Options,
    plan: Value,
}

fn check_pending(steps: &[Step], start: usize, opts: &Options) -> Result<()> {
    let Some(path) = opts.get("--write-root") else {
        return Ok(());
    };
    let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority())?;
    let mut owners = std::collections::BTreeMap::new();
    for (offset, step) in steps.iter().enumerate() {
        let index = start + offset;
        let targets = step.plan["targets"]
            .as_object()
            .context("invalid step targets")?;
        for target in targets.values().filter(|t| t["mustBeAbsent"] == true) {
            let paths = target["paths"]
                .as_array()
                .context("invalid output targets")?;
            for path in paths {
                let path = path.as_str().context("invalid output name")?;
                // Conservative across filesystems. A single step can have
                // alternative branches that publish the same output.
                if let Some(previous) = owners.insert(path.to_lowercase(), index + 1) {
                    ensure!(
                        previous == index + 1,
                        "steps {previous} and {} share an output name, use distinct names",
                        index + 1
                    );
                }
                super::preview::check_absent(&dir, std::iter::once(path))?;
            }
        }
    }
    Ok(())
}

pub fn execute(
    action: &str,
    files: Vec<String>,
    mut opts: Options,
    phase: &mut &'static str,
    session: &mut Session,
) -> Result<Value> {
    *phase = "workflow";
    ensure!(
        matches!(action, "plan" | "run" | "resume"),
        "expected workflow plan, run or resume"
    );
    let n = files.len();
    ensure!(
        (2..=MAX).contains(&n) && files.iter().all(|s| s.ends_with(".jlt")),
        "expected 2 to {MAX} saved .jlt steps"
    );
    let one = opts.remove("--one").is_some();
    let approval = opts.remove("--approve-plan");
    ensure!(
        action != "plan" || (!one && approval.is_none()),
        "workflow plan cannot approve or run steps"
    );
    let root = private(
        opts.get("--journal")
            .context("workflow requires --journal")?,
    )?;
    let request = request_hash(
        &opts
            .remove("--request-id")
            .context("workflow requires --request-id")?,
    )?;
    let args = inputs(opts.remove("--args"), n)?;
    opts.insert("--require-permissions".into(), String::new());
    let bytes = session.bytes;
    ensure!(bytes >= 4, "workflow gates need at least 4 output bytes");
    let (previous, start, mut ids) = if action == "resume" {
        let manifest = read(&root, &request, "request")?;
        let recorded = manifest["steps"].as_array().context("invalid workflow")?;
        ensure!(
            recorded.len() == n && manifest["planId"].as_str() == approval.as_deref(),
            "workflow differs from approved plan or missing --approve-plan"
        );
        let receipt = lookup(&root, &manifest, false)?;
        ensure!(
            receipt["status"] == "paused",
            "workflow is not paused, check receipt before proceeding"
        );
        let completed = receipt["completed"]
            .as_u64()
            .context("missing checkpoint")? as usize;
        ensure!(completed < n, "invalid workflow checkpoint");
        let budget = (completed > 0)
            .then(|| Budget::restore(&receipt["remaining"]))
            .transpose()?;
        let prefix = recorded[..completed].to_vec();
        (Some((manifest, budget)), completed, prefix)
    } else {
        (None, 0, Vec::with_capacity(n))
    };
    let mut steps = Vec::new();
    for (i, (file, input)) in files.into_iter().zip(args).enumerate().skip(start) {
        let mut options = opts.clone();
        // These internal keys cannot be passed on the command line. Identical
        // scripts in two positions still have separate reservations.
        options.insert("workflow".into(), format!("{request}/{}", i + 1));
        options.insert("--args".into(), input.to_string());
        if i + 1 < n {
            options.insert("checkpoint".into(), String::new());
            options.insert("--retain-seconds".into(), "0".into());
        }
        let plan = dispatch("plan", file.clone(), options.clone(), bytes, phase, session)
            .with_context(|| format!("workflow step {}", i + 1))?
            .context("missing step plan")?;
        ids.push(plan["planId"].clone());
        steps.push(Step {
            file,
            opts: options,
            plan,
        });
    }
    *phase = "workflow";
    let ids = Value::Array(ids);
    let id = fingerprint(&ids)?;
    if action == "plan" {
        check_pending(&steps, 0, &opts)?;
        session.bytes = 4096;
        let summary = steps
            .iter()
            .map(|s| {
                let mut step = json!({"planId":s.plan["planId"],"effects":s.plan["effects"],"targets":s.plan["targets"]});
                if let Some(methods) = s.plan.get("parallel") {
                    step["parallel"] = methods.clone();
                    step["workers"] = s.plan["limits"]["workers"].clone();
                }
                step
            })
            .collect::<Vec<_>>();
        let last = &steps[n - 1].plan;
        return Ok(json!({"planId":id,"steps":summary,"limits":last["limits"],
            "strictPrivacy":last["strictPrivacy"],"retainSeconds":last["retainSeconds"]}));
    }
    ensure!(
        approval.as_deref() == Some(id.as_str()),
        "workflow differs from approved plan or missing --approve-plan"
    );
    let manifest = json!({"planId":id,"steps":ids,"status":"unknown","next":"reconcile"});
    check_pending(&steps, start, &opts)?;
    let budget = if let Some((recorded, budget)) = previous {
        ensure!(
            recorded == manifest,
            "request belongs to a different workflow"
        );
        budget
    } else {
        let budget = Budget::restore(&steps[0].plan["limits"])?;
        publish(&root, &request, "request", &manifest)
            .context("request already reserved or journal unavailable, check receipt")?;
        publish(&root, &id, "claim", &manifest)
            .context("workflow already reserved or journal unavailable")?;
        Some(budget)
    };
    session.budget = Some(match budget {
        Some(budget) => budget,
        None => Budget::restore(&steps[0].plan["limits"])?,
    });
    for (offset, mut step) in steps.into_iter().enumerate() {
        let i = start + offset;
        // Re-check bytes and grants again immediately before reservation.
        step.opts.insert(
            "--approve-plan".into(),
            step.plan["planId"]
                .as_str()
                .context("invalid step id")?
                .into(),
        );
        let value = dispatch("run", step.file, step.opts, bytes, phase, session)
            .with_context(|| format!("workflow step {}", i + 1))?
            .context("missing step result")?;
        if i + 1 == n {
            // The normal CLI output path validates and commits the final answer.
            return Ok(value);
        }
        *phase = "checkpoint";
        ensure!(
            value == true,
            "workflow step {} returned false, check receipt",
            i + 1
        );
        limits::checkpoint();
        session.complete(&value, "true")?;
        if one {
            session.bytes = 4096;
            return lookup(&root, &manifest, false);
        }
    }
    anyhow::bail!("no pending step")
}

pub(super) fn lookup(root: &Dir, manifest: &Value, resume: bool) -> Result<Value> {
    let id = fingerprint(&manifest["steps"])?;
    ensure!(manifest["planId"] == id, "workflow reservation mismatch");
    let steps = manifest["steps"].as_array().context("invalid workflow")?;
    let n = steps.len();
    ensure!((2..=MAX).contains(&n), "invalid workflow length");
    // The request is published first. A crash, storage failure or concurrent
    // lookup can leave only this record. Never infer an untouched first step.
    if !root.try_exists(name(&id, "claim"))? {
        ensure!(!resume, "workflow reservation unconfirmed, do not repeat");
        return Ok(json!({"planId":id,"total":n,"status":"unknown","next":"reconcile"}));
    }
    ensure!(
        read(root, &id, "claim")? == *manifest,
        "workflow reservation mismatch"
    );
    let mut progress = json!({"planId":id,"total":n});
    for (i, item) in steps.iter().enumerate() {
        let key = item.as_str().context("invalid step")?;
        ensure!(
            key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid step id"
        );
        progress["completed"] = json!(i);
        progress["stepId"] = json!(key);
        let claimed = root.try_exists(name(key, "claim"))?;
        let done = root.try_exists(name(key, "done"))?;
        if !claimed {
            ensure!(!done, "missing step reservation");
            ensure!(
                !resume,
                "workflow unfinished, use workflow resume with the approved steps"
            );
            progress["status"] = json!("paused");
            progress["next"] = json!("continue");
            progress["nextStep"] = json!(i + 1);
            return Ok(progress);
        }
        let claim = read(root, key, "claim")?;
        ensure!(
            claim["planId"] == key && claim["status"] == "unknown",
            "invalid step reservation"
        );
        let status = if done {
            outcome(root, key, false)?
        } else {
            claim
        };
        if status["status"] != "completed" {
            ensure!(
                !resume,
                "step {} needs reconciliation, do not repeat",
                i + 1
            );
            progress["status"] = status["status"].clone();
            progress["step"] = json!(i + 1);
            progress["next"] = json!("reconcile");
            return Ok(progress);
        }
        progress["remaining"] = status["remaining"].clone();
        if i + 1 == n {
            if resume {
                return outcome(root, key, true);
            }
            progress["completed"] = json!(n);
            progress["status"] = json!("completed");
            for field in ["next", "answerState", "answerExpiresAt", "resumable"] {
                if let Some(v) = status.get(field) {
                    progress[field] = v.clone();
                }
            }
            return Ok(progress);
        }
    }
    anyhow::bail!("invalid workflow")
}
