//! Resolve only literals and immutable parameters. Never evaluate user code
//! to discover a path, and never drop an unresolved alternative.
use super::Options;
use crate::{
    adapters, catalog, explain, git,
    permissions::Policy,
    runtime::{Data, Grants},
    syntax::{Arguments, Expr, Item},
    toolkit,
};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

#[derive(Clone, Ord, PartialOrd, Eq, PartialEq)]
enum Path {
    Literal(Rc<str>),
    Param(usize),
    Dynamic,
}
impl Path {
    fn of(owner: &Item, arg: &Expr) -> Self {
        match arg {
            Expr::Str(s) => Self::Literal(s.as_str().into()),
            Expr::Var(v) => owner
                .params
                .iter()
                .position(|(name, _)| name == v.as_str())
                .map_or(Self::Dynamic, Self::Param),
            _ => Self::Dynamic,
        }
    }
}

#[derive(Default, Clone)]
pub struct Targets(BTreeSet<(&'static str, Path)>);

pub struct Preview {
    pub report: Value,
    pub outputs: BTreeSet<String>,
}

impl Targets {
    fn add(&mut self, key: &'static str, path: Path) -> Result<()> {
        self.0.insert((key, path));
        ensure!(
            self.0.len() <= 128,
            "more than 128 plan targets, split the task"
        );
        Ok(())
    }
    pub fn method(&mut self, owner: &Item, kind: &str, op: &str, args: &[Expr]) -> Result<()> {
        if let Some((key, index)) = catalog::find(kind, op).and_then(|method| method.output_path) {
            return self.add(key, Path::of(owner, &args[index]));
        }
        let (key, index) = match (kind, op) {
            ("ReadDir", "read") => ("repo.read", 0),
            ("Cron", "install") => ("cron.install", 0),
            ("Git", "propose") => {
                if let Expr::List(extra) = &args[3] {
                    for row in extra {
                        let path = match row {
                            Expr::Record(_, fields) | Expr::Output(fields) => fields
                                .iter()
                                .find(|(name, _)| name == "path")
                                .map_or(Path::Dynamic, |(_, e)| Path::of(owner, e)),
                            _ => Path::Dynamic,
                        };
                        self.add("git.propose", path)?;
                    }
                } else {
                    self.add("git.propose", Path::Dynamic)?;
                }
                ("git.propose", 0)
            }
            _ => return Ok(()),
        };
        self.add(key, Path::of(owner, &args[index]))
    }
    pub fn call(
        &mut self,
        owner: &Item,
        callee: &Self,
        function: &Item,
        args: &Arguments,
        indices: &[usize],
    ) -> Result<()> {
        for (key, path) in &callee.0 {
            let resolved = match path {
                Path::Param(i) => {
                    if let Some(at) = indices.iter().position(|v| v == i) {
                        Path::of(owner, &args[at].1)
                    } else {
                        function
                            .defaults
                            .get(&function.params[*i].0)
                            .and_then(Value::as_str)
                            .map_or(Path::Dynamic, |s| Path::Literal(s.into()))
                    }
                }
                other => other.clone(),
            };
            self.add(key, resolved)?;
        }
        Ok(())
    }

    pub fn prepare(
        &self,
        opts: &Options,
        required: &Policy,
        data: &[Data],
        grants: &mut Grants,
    ) -> Result<Preview> {
        let pin = opts.contains_key("--pin-reads");
        let strict = opts.contains_key("--require-static-writes");
        let mut report = json!({});
        let mut outputs = BTreeSet::new();
        for key in required {
            let kind = explain::effect(key);
            if pin && key.starts_with("repo.") {
                ensure!(
                    key == "repo.read",
                    "--pin-reads only supports repo.read and typed repo.json"
                );
            }
            if kind == "read" && key != "repo.read" {
                continue;
            }
            let mut paths = BTreeSet::new();
            let mut dynamic = false;
            for (_, value) in self.0.iter().filter(|(op, _)| op == key) {
                let path = match value {
                    Path::Literal(s) => Some(s.as_ref()),
                    Path::Param(i) => data.get(*i).and_then(Data::str),
                    Path::Dynamic => None,
                };
                if let Some(path) = path {
                    ensure!(
                        path.len() <= 1024 && !path.contains(char::is_control),
                        "invalid plan target"
                    );
                    paths.insert(path);
                } else {
                    dynamic = true;
                }
            }
            let mut target = json!({"dynamic":dynamic,"paths":paths});
            match key.as_str() {
                "out.create" | "out.copy" | "out.writeJson" => {
                    for path in &paths {
                        toolkit::output_name(path, key == "out.writeJson")?;
                        outputs.insert((*path).to_owned());
                    }
                    target["mustBeAbsent"] = json!(true);
                }
                "repo.read" => {
                    for path in &paths {
                        toolkit::checked_parts(path)?;
                    }
                    target["pinned"] = json!(pin);
                    if pin {
                        ensure!(
                            !dynamic && !paths.is_empty(),
                            "--pin-reads requires literal paths or string parameters"
                        );
                        ensure!(
                            paths.len() <= 32 && paths.len() <= grants.calls_left,
                            "too many reads to pin"
                        );
                        let mut files = BTreeMap::new();
                        let mut left = 16 << 20;
                        for path in paths {
                            let view = toolkit::bounded_document(
                                grants.root.as_ref().context("missing input root")?,
                                path,
                                left,
                            )?;
                            ensure!(view.hidden.is_empty(), "cannot pin a redacted input");
                            left -= view.text.len() as u64;
                            files.insert(path.to_owned(), view.text);
                        }
                        grants.pinned = Some(files);
                    }
                }
                "git.propose" => {
                    for path in &paths {
                        ensure!(
                            path.len() <= 512 && toolkit::checked_parts(path)?.len() <= 24,
                            "invalid Git target"
                        );
                    }
                    let id = grants
                        .git
                        .approval
                        .as_deref()
                        .context("missing edit approval")?;
                    ensure!(
                        id.len() == 64
                            && id
                                .bytes()
                                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                        "invalid edit approval"
                    );
                    target["createRef"] = json!(format!("refs/jialat/edits/{id}"));
                    target["requiresApprovedHead"] = json!(true);
                }
                "git.withdraw" | "git.apply" | "git.undo" => {
                    let receipt = match key.as_str() {
                        "git.apply" => &grants.git.apply_receipt,
                        "git.undo" => &grants.git.undo_receipt,
                        _ => &grants.git.withdrawal,
                    };
                    let (id, commit) =
                        git::receipt(receipt.as_deref().context("missing Git receipt")?)?;
                    target = json!({"dynamic":false,"requiresCommit":commit,"deleteRef":format!("refs/jialat/edits/{id}")});
                    if key == "git.undo" {
                        target["deleteRef"] = json!(format!("refs/jialat/applied/{id}"));
                        target["deleteBranch"] = json!(format!("jialat/{id}"));
                    } else if key == "git.apply" {
                        target["createBranch"] = json!("jialat/<generated>");
                        target["dynamic"] = json!(true);
                    }
                }
                "cron.install" => {
                    adapters::cron(&grants.job, &grants.approved, None)?;
                    ensure!(
                        paths.iter().all(|s| *s == grants.approved),
                        "schedule differs from --install-cron"
                    );
                    target = json!({"dynamic":dynamic,"approvedSchedule":grants.approved});
                }
                _ => target = json!({"dynamic":true,"external":true}),
            }
            ensure!(
                !strict || kind == "read" || target["dynamic"] == false,
                "unresolved target for {key} under --require-static-writes"
            );
            report[key] = target;
        }
        if strict && grants.output.is_some() {
            grants.output_paths = Some(outputs.clone());
        }
        Ok(Preview { report, outputs })
    }
}

#[derive(Debug)]
pub(crate) struct OutputExists;
impl std::fmt::Display for OutputExists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("planned output already exists")
    }
}
impl std::error::Error for OutputExists {}

pub(crate) fn check_absent(root: &Dir, paths: impl Iterator<Item = impl AsRef<str>>) -> Result<()> {
    for path in paths {
        ensure!(!toolkit::exists(root, path.as_ref())?, OutputExists);
    }
    Ok(())
}
