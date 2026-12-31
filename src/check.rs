use crate::syntax::Reduction;
use crate::syntax::{Expr, Item, Program, Records, Statement, Stmt, Ty};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Contract {
    pub ensure_lines: BTreeSet<usize>,
    pub parallel: BTreeSet<String>,
    pub targets: crate::control::preview::Targets,
    pub loops: Vec<Value>,
    pub interpreted: BTreeSet<String>,
    pub reductions: BTreeMap<usize, Item>,
    pub integer_reductions: BTreeSet<usize>,
    pub complete_search: bool,
    pub uses: BTreeMap<String, BTreeSet<String>>,
    pub errors: BTreeSet<&'static str>,
    pub kernels: BTreeSet<String>,
}
pub fn builtins(records: &mut Records) -> Result<()> {
    use Ty::*;
    for (name, values) in [
        (
            "Retention",
            &["saved", "unavailable", "withheld", "incomplete"][..],
        ),
        ("OutputStream", &["stdout", "stderr"][..]),
        (
            "SearchSkipReason",
            &[
                "binary",
                "invalidUtf8",
                "credential",
                "privateKey",
                "literalCredential",
                "personalData",
                "sensitiveData",
            ][..],
        ),
        (
            "Outcome",
            &["passed", "failed", "skipped", "timeout", "unknown"][..],
        ),
        (
            "ProjectAdapter",
            &[
                "cargo", "npm", "python", "go", "maven", "gradle", "deno", "composer", "dotnet",
            ],
        ),
        (
            "ErrorCode",
            &["IOError", "EncodeError", "DecodeError", "ModuleError"],
        ),
        (
            "TemperatureSource",
            &["file", "hwmon", "macos", "unavailable"],
        ),
        (
            "GitStatus",
            &["", "M", "T", "A", "D", "R", "C", "U", "?", "!"],
        ),
    ] {
        records.add_literals(
            name.into(),
            values.iter().map(|s| (s.to_string(), vec![])).collect(),
        )?;
    }
    for (name, fields) in [
        (
            "SearchSummary",
            vec![
                ("visibleMatches", Int),
                ("complete", Bool),
                ("sensitiveSkipped", Int),
                ("binarySkipped", Int),
                ("invalidUtf8Skipped", Int),
                ("redactions", Int),
            ],
        ),
        (
            "SearchSkip",
            vec![
                ("path", String),
                ("category", Record("SearchSkipReason".into())),
                ("line", Optional(Box::new(Int))),
            ],
        ),
        (
            "FileStat",
            vec![("path", String), ("bytes", Int), ("directory", Bool)],
        ),
        (
            "Hit",
            vec![
                ("path", String),
                ("line", Int),
                ("column", Int),
                ("text", String),
            ],
        ),
        ("LogLine", vec![("line", Int), ("text", String)]),
        (
            "LogPage",
            vec![
                ("lines", Record("LogLine".into()).list()),
                ("next", String),
                ("more", Bool),
                ("pending", Bool),
                ("redactions", Int),
            ],
        ),
        (
            "Excerpt",
            vec![
                ("path", String),
                ("first", Int),
                ("text", String),
                ("redactions", Int),
            ],
        ),
        (
            "Manifest",
            vec![
                ("path", String),
                ("adapter", Record("ProjectAdapter".into())),
                ("actions", String.list()),
            ],
        ),
        (
            "Memory",
            vec![
                ("totalBytes", Int),
                ("availableBytes", Int),
                ("usedBytes", Int),
            ],
        ),
        (
            "Change",
            vec![
                ("path", String),
                ("index", Record("GitStatus".into())),
                ("worktree", Record("GitStatus".into())),
                ("untracked", Bool),
                ("original", String),
            ],
        ),
        (
            "EditPlan",
            vec![
                ("id", String),
                ("base", String),
                ("path", String),
                ("line", Int),
                ("column", Int),
                ("old", String),
                ("replacement", String),
                ("also", Record("PlannedEdit".into()).list()),
            ],
        ),
        (
            "PlannedEdit",
            vec![
                ("path", String),
                ("line", Int),
                ("column", Int),
                ("old", String),
                ("replacement", String),
            ],
        ),
        (
            "FileEdit",
            vec![("path", String), ("old", String), ("replacement", String)],
        ),
        ("Proposal", vec![("commit", String), ("receipt", String)]),
        (
            "AppliedEdit",
            vec![("branch", String), ("commit", String), ("receipt", String)],
        ),
        ("Commit", vec![("id", String), ("subject", String)]),
        ("Diff", vec![("paths", String.list()), ("text", String)]),
        (
            "Capture",
            vec![
                ("exitCode", Int),
                ("timedOut", Bool),
                ("complete", Bool),
                ("retention", Record("Retention".into())),
                ("stdoutRef", optional(String)),
                ("stderrRef", optional(String)),
                ("stdoutTail", optional(String)),
                ("stderrTail", optional(String)),
                ("stdoutOmittedBytes", optional(Int)),
                ("stderrOmittedBytes", optional(Int)),
            ],
        ),
        (
            "OutputPage",
            vec![
                ("stream", Record("OutputStream".into())),
                ("first", Int),
                ("text", String),
                ("more", Bool),
                ("next", optional(Int)),
            ],
        ),
        (
            "Run",
            vec![
                ("exitCode", Int),
                ("timedOut", Bool),
                ("stdout", String),
                ("stderr", String),
                ("complete", Bool),
            ],
        ),
        (
            "TestRun",
            vec![("exitCode", Int), ("timedOut", Bool), ("complete", Bool)],
        ),
        (
            "Failure",
            vec![
                ("name", String),
                ("message", String),
                ("path", optional(String)),
                ("line", optional(Int)),
            ],
        ),
        (
            "Tests",
            vec![
                ("failures", Record("Failure".into()).list()),
                ("recognized", Bool),
                ("withheld", Bool),
                ("truncated", Bool),
                ("stdoutTail", optional(String)),
                ("stderrTail", optional(String)),
                ("status", Record("Outcome".into())),
                ("passed", optional(Int)),
                ("failed", optional(Int)),
                ("run", optional(Record("TestRun".into()))),
            ],
        ),
        (
            "Verification",
            vec![
                ("commit", String),
                ("scoped", Bool),
                ("files", Int),
                ("tests", Record("Tests".into())),
            ],
        ),
        (
            "Error",
            vec![("code", Record("ErrorCode".into())), ("message", String)],
        ),
        ("FileInfo", vec![("path", String), ("bytes", Int)]),
        (
            "Disk",
            vec![
                ("totalBytes", Int),
                ("freeBytes", Int),
                ("availableBytes", Int),
            ],
        ),
        (
            "Temperature",
            vec![
                ("available", Bool),
                ("celsius", Array),
                ("source", Record("TemperatureSource".into())),
            ],
        ),
        (
            "SystemInfo",
            vec![
                ("platform", String),
                ("architecture", String),
                ("parallelism", Int),
            ],
        ),
        (
            "Schedule",
            vec![("entry", String), ("installed", Bool), ("changed", Bool)],
        ),
    ] {
        let schema = fields
            .into_iter()
            .map(|(key, ty)| (key.into(), (ty, None)))
            .collect();
        ensure!(
            !records.variants.contains_key(name) && records.insert(name.into(), schema).is_none(),
            "reserved type {name}"
        );
    }
    Ok(())
}

fn choice(records: &Records, name: &str, value: Option<&str>) -> Result<()> {
    let cases = &records.variants[name];
    ensure!(
        value.is_some_and(|s| cases.contains_key(s)),
        "expected {name}, choose {}",
        cases
            .keys()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    Ok(())
}

pub fn validate(records: &Records, ty: &Ty, v: &mut Value, path: &str) -> Result<()> {
    let ok = match ty {
        Ty::Json => true,
        Ty::Optional(inner) => {
            if v.is_null() {
                return Ok(());
            }
            return validate(records, inner, v, path);
        }
        Ty::Int => v.is_i64(),
        Ty::String => v.is_string(),
        Ty::Float => {
            if let Some(f) = v.as_f64() {
                *v = serde_json::json!(f);
                true
            } else {
                false
            }
        }
        Ty::Bool => v.is_boolean(),
        Ty::Map(key, item) => {
            let entries = v
                .as_object_mut()
                .with_context(|| format!("{path}: expected {}", ty.name()))?;
            for (k, value) in entries {
                if **key == Ty::Int {
                    ensure!(
                        k.parse::<i64>().is_ok_and(|n| n.to_string() == *k),
                        "{path}: expected canonical integer map key"
                    );
                }
                validate(
                    records,
                    item,
                    value,
                    &format!("{path}[{}]", serde_json::to_string(k)?),
                )?;
            }
            true
        }
        Ty::List(_) | Ty::Array => {
            let elem = ty.element()?;
            let rows = v
                .as_array_mut()
                .with_context(|| format!("{path}: expected {}", ty.name()))?;
            // Strings need no normalization. Construct the indexed path
            // only on failure, including for large arrays of log lines.
            if elem == Ty::String {
                if let Some(i) = rows.iter().position(|row| !row.is_string()) {
                    bail!("{path}[{i}]: expected string");
                }
            } else {
                for (i, row) in rows.iter_mut().enumerate() {
                    validate(records, &elem, row, &format!("{path}[{i}]"))?;
                }
            }
            true
        }
        Ty::Record(n) if records.is_literal(n) => {
            choice(records, n, v.as_str()).with_context(|| format!("{path}: invalid {n}"))?;
            true
        }
        Ty::Record(n) => {
            // A Run with no readable streams is still a valid nested result.
            // Reject missing, extra or mistyped metadata on this alternative.
            if n == "Run" && v.get("complete") == Some(&Value::Bool(false)) {
                let count = |field: &str| v.get(field).is_some_and(|n| n.is_null() || n.is_u64());
                ensure!(
                    v.as_object().is_some_and(|obj| obj.len() == 5)
                        && v["exitCode"].is_i64()
                        && v["timedOut"].is_boolean()
                        && count("stdoutOmittedBytes")
                        && count("stderrOmittedBytes"),
                    "{path}: expected incomplete Run metadata"
                );
                return Ok(());
            }
            if let Some(cases) = records.variants.get(n) {
                let obj = v
                    .as_object_mut()
                    .with_context(|| format!("{path}: expected {n}"))?;
                let tag = obj
                    .get("kind")
                    .and_then(Value::as_str)
                    .with_context(|| format!("{path}.kind: missing variant tag"))?;
                let fields = cases
                    .get(tag)
                    .with_context(|| format!("{path}.kind: unknown {n} variant"))?;
                ensure!(
                    obj.len() == fields.len() + 1,
                    "{path}: unexpected variant payload"
                );
                for (field, t) in fields {
                    let value = obj
                        .get_mut(field)
                        .with_context(|| format!("{path}.{field}: missing field"))?;
                    validate(records, t, value, &format!("{path}.{field}"))?;
                }
                return Ok(());
            }
            let fields = records
                .get(n)
                .with_context(|| format!("unknown type {n}"))?;
            let obj = v
                .as_object_mut()
                .with_context(|| format!("{path}: expected {n}"))?;
            for key in obj.keys() {
                ensure!(fields.contains_key(key), "{path}.{key}: unknown field");
            }
            for (name, (field, default)) in fields {
                if let Some(value) = default {
                    obj.entry(name.clone()).or_insert_with(|| value.clone());
                }
                let value = obj
                    .get_mut(name)
                    .with_context(|| format!("{path}.{name}: missing field"))?;
                validate(records, field, value, &format!("{path}.{name}"))?;
            }
            true
        }
        _ => false,
    };
    ensure!(ok, "{path}: expected {}", ty.name());
    Ok(())
}

fn known(records: &Records, t: &Ty) -> Result<()> {
    if let Ty::Record(n) = t {
        ensure!(
            records.contains_key(n) || records.variants.contains_key(n),
            "unknown record '{n}'"
        )
    }
    if let Ty::Map(key, value) = t {
        ensure!(
            matches!(key.as_ref(), Ty::String | Ty::Int),
            "map keys must be string or int"
        );
        known(records, value)?;
    }
    if let Ty::List(t) | Ty::Optional(t) = t {
        known(records, t)?
    }
    Ok(())
}

#[derive(Clone)]
struct Summary {
    ensure_lines: BTreeSet<usize>,
    parallel: BTreeSet<String>,
    targets: crate::control::preview::Targets,
    result: Ty,
    uses: BTreeMap<String, BTreeSet<String>>,
    errors: BTreeSet<&'static str>,
    kernels: BTreeSet<String>,
    interpreted: BTreeSet<String>,
}
#[derive(Default)]
struct Analysis {
    planning: bool,
    loops: Option<Vec<(usize, String, &'static str)>>,
    done: BTreeMap<String, Summary>,
    active: BTreeSet<String>,
    reductions: BTreeMap<usize, Item>,
    integer_reductions: BTreeSet<usize>,
    complete_search: bool,
}
fn accepts(expected: &Ty, actual: &Ty) -> bool {
    expected == actual
        || matches!(expected,Ty::Optional(inner) if actual==&Ty::Null || inner.as_ref()==actual)
}
// Find one type for two return paths. This never converts a value: null makes
// a field nullable, and `fits` then checks each string against a closed set.
fn join(records: &Records, a: &Ty, b: &Ty) -> Option<Ty> {
    Some(match (a, b) {
        _ if a == b => a.clone(),
        // A search and a document are views with their own output rules.
        (Ty::Null, Ty::Hits | Ty::Document) | (Ty::Hits | Ty::Document, Ty::Null) => return None,
        (Ty::Null, t) | (t, Ty::Null) => optional(t.clone()),
        (Ty::Optional(x), y) | (y, Ty::Optional(x)) => {
            let y = if let Ty::Optional(y) = y { y } else { y };
            optional(join(records, x, y)?)
        }
        (Ty::String, t) | (t, Ty::String) if records.literal_type(t).is_some() => t.clone(),
        (Ty::List(x), Ty::List(y)) => join(records, x, y)?.list(),
        (Ty::Output(x), Ty::Output(y)) if x.keys().eq(y.keys()) => Ty::Output(
            x.iter()
                .map(|(k, t)| Some((k.clone(), join(records, t, &y[k])?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

// Only a constant can stand for a member of a closed set.
fn fits(records: &Records, expr: &Expr, actual: &Ty, target: &Ty) -> Result<()> {
    if accepts(target, actual) {
        return Ok(());
    }
    let target = match target {
        Ty::Optional(inner) => inner,
        other => other,
    };
    let actual = match actual {
        Ty::Optional(inner) => inner,
        other => other,
    };
    match (expr, actual, target) {
        _ if actual == target => Ok(()),
        (Expr::Output(fields), Ty::Output(from), Ty::Output(to)) => {
            for (key, value) in fields {
                fits(records, value, &from[key], &to[key])
                    .with_context(|| format!("field {key}"))?;
            }
            Ok(())
        }
        (Expr::List(items), Ty::List(from), Ty::List(to)) => {
            for item in items {
                fits(records, item, from, to)?;
            }
            Ok(())
        }
        (Expr::Str(value), _, _) if records.literal_type(target).is_some() => {
            choice(records, records.literal_type(target).unwrap(), Some(value))
        }
        (Expr::Var(name), Ty::String, _) if records.literal_type(target).is_some() => bail!(
            "expected {0}, got string. Declare it as let {name}: {0} = ...",
            target.name()
        ),
        _ => Err(crate::diagnostic::mismatch(target, actual)),
    }
}

fn optional(ty: Ty) -> Ty {
    if matches!(ty, Ty::Optional(_)) {
        ty
    } else {
        Ty::Optional(Box::new(ty))
    }
}
struct Checker<'a, 'b> {
    analysis: &'b mut Analysis,
    kernel: bool,
    early: Vec<(&'a Expr, Ty)>,
    in_text: bool,
    item: &'a Item,
    program: &'a Program,
    slots: BTreeMap<String, usize>,
    names: BTreeMap<String, Ty>,
    // Assignment always uses the declared type, even in a narrowed branch.
    mutable: BTreeMap<String, Ty>,
    info: Contract,
}
impl<'a> Checker<'a, '_> {
    fn bind(&mut self, name: &str, ty: Ty) -> Result<()> {
        ensure!(
            name != "json"
                && (self.item.inferred_handles || !self.item.needs.contains_key(name))
                && !self.names.contains_key(name),
            "duplicate or reserved binding '{name}'"
        );
        let slot = self.slots.len();
        self.slots.entry(name.into()).or_insert(slot);
        self.names.insert(name.into(), ty);
        Ok(())
    }
    fn match_expr(
        &mut self,
        subject: &Expr,
        arms: &[crate::syntax::Arm],
        expected: Option<&Ty>,
    ) -> Result<Ty> {
        let Ty::Record(ty) = self.expr(subject, false)? else {
            bail!("match requires a variant")
        };
        let cases = self
            .program
            .records
            .variants
            .get(&ty)
            .context("match requires a variant")?;
        self.match_arms(&ty, cases, arms, expected)
    }
    fn match_arms(
        &mut self,
        ty: &str,
        cases: &crate::syntax::Cases,
        arms: &[crate::syntax::Arm],
        expected: Option<&Ty>,
    ) -> Result<Ty> {
        let mut seen = BTreeSet::new();
        let mut result = expected.cloned();
        for arm in arms {
            ensure!(
                arm.literal == self.program.records.is_literal(ty),
                "incorrect pattern for {ty}"
            );
            ensure!(seen.insert(&arm.tag), "duplicate case {}", arm.tag);
            let fields = cases
                .get(&arm.tag)
                .with_context(|| format!("unknown case {}", arm.tag))?;
            ensure!(
                fields.len() == arm.names.len(),
                "wrong number of bindings for {}",
                arm.tag
            );
            for (binding, (_, t)) in arm.names.iter().zip(fields) {
                self.bind(binding, t.clone())?
            }
            if let Some(t) = &result {
                self.expect(&arm.value, t)?
            } else {
                result = Some(self.expr(&arm.value, false)?)
            }
            for binding in &arm.names {
                self.names.remove(binding);
            }
        }
        for tag in cases.keys() {
            ensure!(seen.contains(tag), "missing case {tag}");
        }
        result.context("empty match")
    }
    fn map_entries(&mut self, items: &[(Expr, Expr)], expected: Option<(&Ty, &Ty)>) -> Result<Ty> {
        let mut seen = BTreeSet::new();
        let mut types = expected.map(|(k, v)| (k.clone(), v.clone()));
        for (key, value) in items {
            let raw = match key {
                Expr::Str(k) => k.clone(),
                Expr::Int(i) => i.to_string(),
                _ => unreachable!(),
            };
            ensure!(seen.insert(raw), "duplicate map key");
            if let Some((k, v)) = &types {
                self.expect(key, k)?;
                self.expect(value, v)?;
            } else {
                let k = self.expr(key, false)?;
                let v = self.expr(value, false)?;
                ensure!(!v.contains_search(), "search results cannot be map values");
                types = Some((k, v));
            }
        }
        let (key, value) = types.context("empty map requires a Map<K, V> annotation")?;
        Ok(Ty::Map(Box::new(key), Box::new(value)))
    }
    fn expect(&mut self, expr: &Expr, ty: &Ty) -> Result<()> {
        if let Expr::Match(subject, arms) = expr {
            self.match_expr(subject, arms, Some(ty))?;
            return Ok(());
        }
        let target = if let Ty::Optional(inner) = ty {
            inner.as_ref()
        } else {
            ty
        };
        if let Ty::Map(key, value) = target {
            if let Expr::Map(items) = expr {
                self.map_entries(items, Some((key, value)))?;
                return Ok(());
            }
            if matches!(expr,Expr::Output(fields) if fields.is_empty()) {
                return Ok(());
            }
        }
        if let Expr::Str(value) = expr {
            if let Some(name) = self.program.records.literal_type(target) {
                return choice(&self.program.records, name, Some(value));
            }
        }
        if let Expr::List(rows) = expr {
            let element = target.element()?;
            for item in rows {
                self.expect(item, &element)?;
            }
            return Ok(());
        }
        let actual = self.expr(expr, false)?;
        let choice = self.program.records.literal_type(&actual).is_some();
        ensure!(
            accepts(ty, &actual) || !choice || *target != Ty::String,
            "expected string, got {}. Convert it with \"{{value}}\"",
            actual.name()
        );
        if !accepts(ty, &actual) {
            return Err(crate::diagnostic::mismatch(ty, &actual));
        }
        Ok(())
    }
    fn method(&mut self, name: &str, op: &str, args: &[Expr]) -> Result<Ty> {
        let pure = matches!(name, "json" | "text");
        if let (false, Some(ty)) = (pure, self.names.get(name)) {
            match crate::catalog::text_method(op) {
                Some(count) => bail!("{op} expects {count} argument(s), got {}", args.len()),
                None => bail!("{} has no method '{op}'", ty.name()),
            }
        }
        let kind = if pure {
            name
        } else {
            self.item
                .needs
                .get(name)
                .with_context(|| format!("missing handle '{name}'"))?
                .as_str()
        };
        let spec = crate::catalog::find(kind, op)
            .with_context(|| format!("unknown operation {kind}.{op}"))?;
        let params = &spec.args;
        ensure!(
            params.len() == args.len(),
            "wrong argument count for {name}.{op}"
        );
        for (arg, (_, ty, _)) in args.iter().zip(params) {
            if *ty == Ty::Json {
                ensure!(
                    !self.expr(arg, false)?.contains_search(),
                    "expected a complete value"
                );
                self.info.errors.insert(if op == "at" {
                    "DecodeError"
                } else {
                    "EncodeError"
                });
            } else {
                self.expect(arg, ty)?;
            }
        }
        if pure {
            return Ok(spec.result.clone());
        }
        // All invocations preflight mutations. Only explicit plans also
        // collect repository reads for display and optional snapshots.
        if self.analysis.planning || kind != "ReadDir" {
            self.info.targets.method(self.item, kind, op, args)?;
        }
        self.info
            .uses
            .entry(name.into())
            .or_default()
            .insert(op.into());
        self.info.errors.insert("IOError");
        Ok(spec.result.clone())
    }
    // Visiting a search needs all of its matches. Anything skipped fails the
    // run, so a script never treats a partial list as complete.
    fn visited(&mut self, ty: Ty) -> Ty {
        if ty != Ty::Hits {
            return ty;
        }
        self.analysis.complete_search = true;
        Ty::Record("Hit".into()).list()
    }
    fn items(&mut self, source: &Expr) -> Result<Ty> {
        let ty = self.expr(source, false)?;
        Ok(self.visited(ty))
    }
    fn parallel_method(&mut self, value: &Expr) -> Result<()> {
        use crate::syntax::ReadCall;
        let (name, op) = match value.parallel_call()? {
            ReadCall::Read(name, _, _) => {
                ensure!(
                    matches!(
                        self.item.needs.get(name).map(String::as_str),
                        Some("ReadDir" | "Web")
                    ),
                    "parallel requires a workspace or web read"
                );
                (name, "read")
            }
            ReadCall::Module(name, op, _) => (name, op),
        };
        let kind = &self.item.needs[name];
        let (alias, _) = crate::catalog::handles()
            .find(|(_, k)| *k == kind)
            .context("unknown parallel handle")?;
        self.info.parallel.insert(format!("{alias}.{op}"));
        Ok(())
    }
    fn collection(&mut self, e: &Expr, reduce: Option<(Reduction, usize)>) -> Result<Ty> {
        let Expr::Collect(body, name, source, guard) = e else {
            unreachable!()
        };
        let ty = self.items(source)?.element()?;
        self.bind(name, ty.clone())?;
        let out = if let Some(pred) = guard {
            self.expect(pred, &Ty::Bool)?;
            let saved = self.names.clone();
            self.refine(pred, true);
            let result = self.expr(body, false)?;
            self.names = saved;
            result
        } else {
            self.expr(body, false)?
        };
        ensure!(
            !out.contains_search(),
            "loop over the search, or use count()"
        );
        self.names.remove(name);
        if let Some((kind, id)) = reduce {
            if ty == Ty::Float && !self.in_text {
                if let Some(kernel) =
                    crate::jit::reduction(id, kind, body, name, guard.as_deref(), &self.names)
                {
                    self.info.kernels.insert(kernel.name.clone());
                    self.analysis.reductions.insert(id, kernel);
                }
            }
        }
        Ok(out.list())
    }
    fn call(&mut self, n: &str, args: &crate::syntax::Arguments) -> Result<Ty> {
        if let Some((ty, fields)) = self.program.records.constructor(n) {
            ensure!(
                fields.len() == args.len(),
                "wrong number of arguments for {n}"
            );
            for ((_, arg), i) in args.iter().zip(crate::syntax::positions(args, fields)?) {
                self.expect(arg, &fields[i].1)?;
            }
            return Ok(Ty::Record(ty.into()));
        }
        let f = self
            .program
            .items
            .iter()
            .find(|item| !item.task && item.name == n)
            .with_context(|| format!("unknown function '{n}'"))?;
        let summary = analyze(self.program, f, self.analysis)?;
        let indices = crate::syntax::positions(args, &f.params)?;
        self.info
            .targets
            .call(self.item, &summary.targets, f, args, &indices)?;
        for (i, (name, _)) in f.params.iter().enumerate() {
            ensure!(
                indices.contains(&i) || f.defaults.contains_key(name),
                "missing argument '{name}'"
            );
        }
        for ((_, arg), i) in args.iter().zip(indices) {
            let (param, ty) = &f.params[i];
            if let Some(handle) = f.needs.get(param) {
                let Expr::Var(alias) = arg else {
                    bail!("expected {handle} handle")
                };
                ensure!(
                    !self.names.contains_key(alias.as_str())
                        && self.item.needs.get(alias.as_str()) == Some(handle),
                    "expected {handle} handle"
                );
                if let Some(ops) = summary.uses.get(param) {
                    self.info
                        .uses
                        .entry(alias.to_string())
                        .or_default()
                        .extend(ops.iter().cloned());
                }
            } else if !(ty == &Ty::Float && matches!(arg, Expr::Int(_))) {
                self.expect(arg, ty)?;
            }
        }
        self.info.kernels.extend(summary.kernels);
        self.info.parallel.extend(summary.parallel);
        self.info.ensure_lines.extend(summary.ensure_lines);
        self.info.interpreted.extend(summary.interpreted);
        self.info.errors.extend(summary.errors);
        Ok(summary.result)
    }
    fn expr(&mut self, e: &Expr, propagate: bool) -> Result<Ty> {
        let ty = self.infer(e, propagate)?;
        ty.check_size()?;
        Ok(ty)
    }
    fn infer(&mut self, e: &Expr, propagate: bool) -> Result<Ty> {
        use Expr::*;
        let fallible = matches!(
            e,
            Decode(..) | DecodeItems(..) | ModuleCall(..) | Parallel(..)
        ) || matches!(e,Method(n,..) if n!="text")
            || matches!(e, Call(n,_) if self.program.items.iter().any(|f| f.name==*n && !f.throws.is_empty()));
        ensure!(
            !fallible || propagate || self.item.inferred_handles,
            "fallible operation requires try"
        );
        ensure!(!propagate || fallible, "try expects a fallible call");
        if self.kernel {
            ensure!(
                matches!(e, Var(_) | Num(_) | Int(_) | Neg(_) | Binary(..)),
                "unsupported kernel expression"
            );
        }
        Ok(match e {
            Var(n) => {
                let ty = self
                    .names
                    .get(n.as_str())
                    .ok_or_else(|| crate::diagnostic::unknown(n.as_str(), self.names.keys()))?;
                n.resolve(self.slots[n.as_str()]);
                ty.clone()
            }
            Str(_) => Ty::String,
            Null => Ty::Null,
            Interpolate(parts) => {
                let previous = self.in_text;
                self.in_text = true;
                for part in parts {
                    let ty = self.expr(part, false)?;
                    ensure!(
                        matches!(ty, Ty::String | Ty::Bool | Ty::Int | Ty::Float)
                            || self.program.records.literal_type(&ty).is_some(),
                        "interpolation expects a scalar"
                    );
                }
                self.in_text = previous;
                Ty::String
            }
            Catch(call, binding, fallback) => {
                let saved = std::mem::take(&mut self.info.errors);
                let result = self.expr(call, true)?;
                self.info.errors = saved;
                self.bind(binding, Ty::Record("Error".into()))?;
                self.expect(fallback, &result)?;
                self.names.remove(binding);
                result
            }
            Match(subject, arms) => self.match_expr(subject, arms, None)?,
            Attempt(..) => bail!("match attempt requires a parallelMap callback"),
            Num(_) => Ty::Float,
            Int(_) => {
                if !self.kernel {
                    Ty::Int
                } else {
                    Ty::Float
                }
            }
            Bool(_) => Ty::Bool,
            Neg(v) => {
                let t = self.expr(v, false)?;
                ensure!(
                    matches!(t, Ty::Float | Ty::Int),
                    "negation expects a number"
                );
                t
            }
            Not(v) => {
                self.expect(v, &Ty::Bool)?;
                Ty::Bool
            }
            Binary(op, l, r) => {
                let a = self.expr(l, false)?;
                if op == "??" {
                    let Ty::Optional(inner) = a else {
                        bail!("expected nullable left operand")
                    };
                    self.expect(r, &inner)?;
                    return Ok(*inner);
                }
                let b = if matches!(op.as_str(), "and" | "or") {
                    // Only the short-circuit path that evaluates r can reach it.
                    let saved = self.names.clone();
                    self.refine(l, op == "and");
                    let rhs = self.expr(r, false)?;
                    self.names = saved;
                    rhs
                } else {
                    self.expr(r, false)?
                };
                if matches!(op.as_str(), "==" | "!=") {
                    for (ty, other, expression) in [(&a, &b, r.as_ref()), (&b, &a, l.as_ref())] {
                        if let Some(name) = self.program.records.literal_type(ty) {
                            if let Str(value) = expression {
                                choice(&self.program.records, name, Some(value))?;
                            } else {
                                ensure!(
                                    ty == other,
                                    "expected {name} or a literal, got {}",
                                    other.name()
                                );
                            }
                            return Ok(Ty::Bool);
                        }
                    }
                }
                if matches!(op.as_str(), "==" | "!=")
                    && matches!(
                        (&a, &b),
                        (Ty::Null, Ty::Optional(_)) | (Ty::Optional(_), Ty::Null)
                    )
                {
                    return Ok(Ty::Bool);
                }
                if self.kernel {
                    ensure!(
                        a == Ty::Float && b == Ty::Float,
                        "expected float64 operands"
                    );
                }
                ensure!(a == b, "cannot combine {} and {}", a.name(), b.name());
                match op.as_str() {
                    "and" | "or" => {
                        ensure!(a == Ty::Bool, "logical operands must be bool");
                        Ty::Bool
                    }
                    "==" | "!=" => {
                        ensure!(
                            matches!(a, Ty::String | Ty::Int | Ty::Bool | Ty::Float),
                            "expected scalar operands"
                        );
                        Ty::Bool
                    }
                    "+" if a == Ty::String => Ty::String,
                    _ => {
                        ensure!(matches!(a, Ty::Int | Ty::Float), "expected numbers");
                        if matches!(op.as_str(), "+" | "-" | "*" | "/") {
                            a
                        } else {
                            Ty::Bool
                        }
                    }
                }
            }
            Call(n, args) => self.call(n, args)?,
            ModuleCall(n, op, args) => {
                ensure!(!self.names.contains_key(n), "expected module handle '{n}'");
                let spec = self
                    .item
                    .needs
                    .get(n)
                    .and_then(|kind| crate::module::for_kind(kind))
                    .and_then(|m| m.methods.get(op))
                    .context("unknown module method")?;
                ensure!(
                    args.len() == spec.params.len(),
                    "wrong module argument count"
                );
                ensure!(
                    args.len() <= 1 || args.iter().all(|(name, _)| name.is_some()),
                    "multiple module arguments require labels"
                );
                for ((_, arg), index) in args
                    .iter()
                    .zip(crate::syntax::positions(args, &spec.params)?)
                {
                    self.expect(arg, &spec.params[index].1)?;
                }
                self.info
                    .uses
                    .entry(n.clone())
                    .or_default()
                    .insert(op.clone());
                self.info.errors.insert("ModuleError");
                spec.result.clone()
            }
            Method(n, m, args) => self.method(n, m, args)?,
            Field(x, key) | OptionalField(x, key) => {
                let mut ty = self.expr(x, false)?;
                let nullable = matches!(e, OptionalField(..));
                if nullable {
                    let Ty::Optional(inner) = ty else {
                        bail!("optional access requires nullable value")
                    };
                    ty = *inner;
                }
                let field = match ty {
                    Ty::Hits if key == "summary" => Ty::Record("SearchSummary".into()),
                    Ty::Hits if key == "skipped" => Ty::Record("SearchSkip".into()).list(),
                    Ty::Hits if key == "hiddenPaths" => Ty::Int,
                    Ty::Document if key == "redactions" => Ty::Int,
                    Ty::Document if matches!(key.as_str(), "text" | "path") => Ty::String,
                    Ty::Record(n) => self
                        .program
                        .records
                        .get(&n)
                        .and_then(|fields| fields.get(key))
                        .with_context(|| format!("unknown field {n}.{key}"))?
                        .0
                        .clone(),
                    Ty::Output(fields) => fields.get(key).context("unknown result field")?.clone(),
                    _ => bail!("{} has no field '{key}'", ty.name()),
                };
                if nullable {
                    optional(field)
                } else {
                    field
                }
            }
            Decode(ty, x) => {
                known(&self.program.records, ty)?;
                self.expect(x, &Ty::String)?;
                self.info.errors.insert("DecodeError");
                ty.clone()
            }
            DecodeItems(ty, x) => {
                known(&self.program.records, ty)?;
                self.expect(x, &Ty::Json.list())?;
                self.info.errors.insert("DecodeError");
                ty.clone()
            }
            Reduce(kind, id, x) => {
                let t = if matches!(x.as_ref(), Collect(..)) {
                    self.collection(x, Some((*kind, *id)))?
                } else {
                    self.expr(x, false)?
                };
                if *kind != Reduction::Count {
                    let element = t.element()?;
                    ensure!(
                        matches!(element, Ty::Float | Ty::Int),
                        "numeric reduction expects int[] or float64[], got {}",
                        t.name()
                    );
                    if element == Ty::Int {
                        self.analysis.integer_reductions.insert(*id);
                    }
                    return Ok(if *kind == Reduction::Sum {
                        element
                    } else {
                        optional(element)
                    });
                }
                ensure!(
                    matches!(t, Ty::Hits | Ty::List(_) | Ty::Array | Ty::Map(..)),
                    "count() expects a map or array"
                );
                Ty::Int
            }
            Try(x) => self.expr(x, true)?,
            List(values) => {
                let first = values
                    .first()
                    .context("empty array requires a type annotation")?;
                let ty = self.expr(first, false)?;
                ensure!(
                    !ty.contains_search(),
                    "loop over the search, or use count()"
                );
                for value in &values[1..] {
                    self.expect(value, &ty)?;
                }
                ty.list()
            }
            Map(items) => self.map_entries(items, None)?,
            Values(map, domain) => {
                let Ty::Map(key, value) = self.expr(map, false)? else {
                    bail!("values() expects a map")
                };
                domain.get_or_init(|| *key == Ty::Int);
                value.list()
            }
            Keys(map, domain) => {
                let Ty::Map(key, _) = self.expr(map, false)? else {
                    bail!("keys() expects a map")
                };
                domain.get_or_init(|| *key == Ty::Int);
                key.list()
            }
            Take(x, n) | Skip(x, n) => {
                let input = self.items(x)?;
                input.element()?;
                self.expect(n, &Ty::Int)?;
                input
            }
            Get(x, i) => {
                let input = self.items(x)?;
                if let Ty::Map(key, value) = input {
                    self.expect(i, &key)?;
                    optional(*value)
                } else {
                    self.expect(i, &Ty::Int)?;
                    optional(input.element()?)
                }
            }
            Index(x, i) => {
                let ty = self.items(x)?.element()?;
                self.expect(i, &Ty::Int)?;
                ty
            }
            SortBy(source, name, body, descending) => {
                let t = self.items(source)?;
                let element = t.element()?;
                self.expect(descending, &Ty::Bool)?;
                self.bind(name, element)?;
                let key = self.expr(body, false)?;
                self.names.remove(name);
                ensure!(
                    matches!(key, Ty::Int | Ty::Float | Ty::String)
                        || self.program.records.literal_type(&key).is_some(),
                    "sortBy expects a string or numeric key, got {}",
                    key.name()
                );
                t
            }
            Collect(..) => self.collection(e, None)?,
            ParallelMap(source, workers, name, body) => {
                let element = self.items(source)?.element()?;
                self.expect(workers, &Ty::Int)?;
                self.bind(name, element)?;
                let output = if let Attempt(call, arms) = body.as_ref() {
                    ensure!(
                        matches!(call.as_ref(), ModuleCall(..)),
                        "match attempt expects a direct MCP read"
                    );
                    let success = self.expr(call, true)?;
                    self.parallel_method(call)?;
                    let cases = BTreeMap::from([
                        ("Ok".into(), vec![("value".into(), success)]),
                        (
                            "Err".into(),
                            vec![("error".into(), Ty::Record("Error".into()))],
                        ),
                    ]);
                    self.match_arms("Result<T>", &cases, arms, None)?
                } else {
                    let output = self.expr(body, false)?;
                    self.parallel_method(body)?;
                    output
                };
                ensure!(
                    !output.contains_search(),
                    "loop over the search, or use count()"
                );
                self.names.remove(name);
                output.list()
            }
            Output(fields) | Parallel(fields) => {
                let concurrent = matches!(e, Parallel(_));
                ensure!(
                    !concurrent || (1..=16).contains(&fields.len()),
                    "parallel requires 1 to 16 named calls"
                );
                let mut types = BTreeMap::new();
                for (key, value) in fields {
                    let t = self.expr(value, concurrent && !matches!(value, Try(_)))?;
                    if concurrent {
                        self.parallel_method(value)?;
                    }
                    ensure!(
                        types.insert(key.clone(), t).is_none(),
                        "duplicate field {key}"
                    );
                }
                Ty::Output(types)
            }
            Record(n, fields) => {
                let schema = self
                    .program
                    .records
                    .get(n)
                    .with_context(|| format!("unknown record {n}"))?;
                let mut seen = BTreeSet::new();
                for (key, val) in fields {
                    ensure!(seen.insert(key), "duplicate field {key}");
                    let (ty, _) = schema
                        .get(key)
                        .with_context(|| format!("unknown field {n}.{key}"))?;
                    self.expect(val, ty)?;
                }
                for (name, (_, default)) in schema {
                    ensure!(
                        seen.contains(name) || default.is_some(),
                        "missing field {n}.{name}"
                    );
                }
                Ty::Record(n.clone())
            }
        })
    }
    // Apply only facts implied by the chosen edge. In particular, a true
    // disjunction says nothing about which operand succeeded.
    fn refine(&mut self, cond: &Expr, positive: bool) {
        match cond {
            Expr::Not(inner) => self.refine(inner, !positive),
            Expr::Binary(op, a, b) if (positive && op == "and") || (!positive && op == "or") => {
                self.refine(a, positive);
                self.refine(b, positive);
            }
            Expr::Binary(op, a, b) if (positive && op == "!=") || (!positive && op == "==") => {
                if let (Expr::Var(name), Expr::Null) | (Expr::Null, Expr::Var(name)) =
                    (a.as_ref(), b.as_ref())
                {
                    if let Some(Ty::Optional(inner)) = self.names.get(name.as_str()) {
                        self.names.insert(name.to_string(), *inner.clone());
                    }
                }
            }
            _ => {}
        }
    }

    // A loop may start another iteration with any value written by its
    // body. Drop stale assumptions before checking the condition and body.
    fn forget_writes(&mut self, stmts: &[Stmt]) {
        for (_, stmt) in stmts {
            match stmt {
                Statement::Set(name, _) => {
                    if let Some(declared) = self.mutable.get(name.as_str()) {
                        self.names.insert(name.to_string(), declared.clone());
                    }
                }
                Statement::If(_, yes, no) => {
                    self.forget_writes(yes);
                    self.forget_writes(no);
                }
                Statement::Loop(_, _, body) | Statement::While(_, body) => self.forget_writes(body),
                _ => {}
            }
        }
    }

    fn block(
        &mut self,
        stmts: &'a [Stmt],
        in_loop: bool,
        edge: Option<(&Expr, bool)>,
    ) -> Result<BTreeMap<String, Ty>> {
        let saved = (self.names.clone(), self.mutable.clone());
        if let Some((cond, positive)) = edge {
            self.refine(cond, positive);
        }
        for (line, s) in stmts {
            self.statement(*line, s, in_loop)
                .map_err(|e| crate::diagnostic::at(e, *line))?;
        }
        self.mutable = saved.1;
        Ok(std::mem::replace(&mut self.names, saved.0))
    }
    fn statement(&mut self, line: usize, s: &'a Statement, in_loop: bool) -> Result<()> {
        use Statement::*;
        match s {
            Let(n, ann, x) => {
                let ty = if let Some(t) = ann {
                    known(&self.program.records, t)?;
                    self.expect(x, t)?;
                    t.clone()
                } else {
                    self.expr(x, false)?
                };
                ensure!(
                    !self.kernel || ty == Ty::Float,
                    "kernel locals must be float64"
                );
                self.bind(n, ty.clone())?;
                n.resolve(self.slots[n.as_str()]);
                self.mutable.insert(n.to_string(), ty);
            }
            Set(n, x) => {
                let declared = self
                    .mutable
                    .get(n.as_str())
                    .with_context(|| format!("'{n}' is undeclared or read-only"))?
                    .clone();
                self.expect(x, &declared)?;
                n.resolve(self.slots[n.as_str()]);
                self.names.insert(n.to_string(), declared);
            }
            Put(name, key, value) => {
                ensure!(
                    self.mutable.contains_key(name.as_str()),
                    "map must be a writable local"
                );
                name.resolve(self.slots[name.as_str()]);
                let Some(Ty::Map(k, v)) = self.names.get(name.as_str()).cloned() else {
                    bail!("indexed assignment requires a map")
                };
                self.expect(key, &k)?;
                self.expect(value, &v)?;
            }
            Push(name, value) => {
                ensure!(!self.kernel, "push is task-only");
                let declared = self.names.get(name.as_str());
                let declared = declared.with_context(|| format!("unknown binding '{name}'"))?;
                let element = match declared.element() {
                    Ok(ty) if self.mutable.contains_key(name.as_str()) => ty,
                    Ok(_) => bail!("'{name}' is read-only. Copy it with let before push"),
                    Err(_) => bail!("push expects an array, got {}", declared.name()),
                };
                name.resolve(self.slots[name.as_str()]);
                self.expect(value, &element)?;
            }
            Loop(it, source, body) => {
                ensure!(!self.kernel || !in_loop, "nested kernel loops unsupported");
                let t = self
                    .names
                    .get(source)
                    .with_context(|| format!("unknown binding '{source}'"))?
                    .clone();
                let t = self.visited(t).element()?;
                self.forget_writes(body);
                self.bind(it, t)?;
                self.block(body, true, None)?;
                if let Some(loops) = &mut self.analysis.loops {
                    let mode = if self.kernel {
                        "jit"
                    } else {
                        crate::loops::mode(it, body, &self.names, &self.program.records)
                            .unwrap_or("interpreted")
                    };
                    loops.push((line, self.item.name.clone(), mode));
                }
                self.names.remove(it);
            }
            If(cond, yes, no) => {
                self.expect(cond, &Ty::Bool)?;
                let then_types = self.block(yes, in_loop, Some((cond, true)))?;
                let else_types = self.block(no, in_loop, Some((cond, false)))?;
                let then_exits = exits(yes);
                let else_exits = exits(no);
                // Only outer bindings can survive the merge. Every path that
                // continues must agree on a narrower type.
                for (name, ty) in &mut self.names {
                    let a = &then_types[name];
                    let b = &else_types[name];
                    if then_exits {
                        *ty = b.clone();
                    } else if else_exits || a == b {
                        *ty = a.clone();
                    } else if let Some(declared) = self.mutable.get(name) {
                        *ty = declared.clone();
                    }
                }
            }
            While(cond, body) => {
                ensure!(!self.kernel, "while is task-only");
                let position = self.analysis.loops.as_ref().map(Vec::len);
                self.forget_writes(body);
                self.expect(cond, &Ty::Bool)?;
                self.block(body, true, Some((cond, true)))?;
                if let (Some(loops), Some(position)) = (&mut self.analysis.loops, position) {
                    loops.insert(
                        position,
                        (
                            line,
                            self.item.name.clone(),
                            crate::loops::while_mode(cond, body, &self.names),
                        ),
                    );
                }
            }
            Break | Continue => ensure!(in_loop && !self.kernel, "expected a task loop"),
            Ensure(condition) => {
                self.expect(condition, &Ty::Bool)?;
                self.info.ensure_lines.insert(line);
            }
            Throw(code, message) => {
                self.expect(message, &Ty::String)?;
                self.info.errors.insert(code);
            }
            Return(expr) => {
                if let Some(ty) = &self.item.returns {
                    self.expect(expr, ty)?;
                } else {
                    let ty = self.expr(expr, false)?;
                    self.early.push((expr, ty));
                }
            }
            Effect(expr) => {
                let call = if let Expr::Try(x) = expr {
                    x.as_ref()
                } else {
                    expr
                };
                ensure!(
                    matches!(call,Expr::Method(_,m,_) if matches!(m.as_str(),"writeJson"|"install"|"create"|"copy")),
                    "only writes or installs can discard a result"
                );
                self.expr(expr, false)?;
            }
        }
        Ok(())
    }
}

fn exits(body: &[Stmt]) -> bool {
    body.iter().any(|(_, stmt)| match stmt {
        Statement::Return(_) | Statement::Break | Statement::Continue | Statement::Throw(..) => {
            true
        }
        Statement::If(_, yes, no) => exits(yes) && exits(no),
        _ => false,
    })
}

fn analyze(program: &Program, item: &Item, analysis: &mut Analysis) -> Result<Summary> {
    if let Some(summary) = analysis.done.get(&item.name) {
        return Ok(summary.clone());
    }
    ensure!(analysis.active.len() < 32, "function nesting exceeds 32");
    ensure!(
        analysis.active.insert(item.name.clone()),
        "recursive call to '{}'",
        item.name
    );
    let mut c = Checker {
        item,
        program,
        analysis,
        kernel: crate::jit::eligible(item),
        early: vec![],
        in_text: false,
        slots: BTreeMap::new(),
        names: BTreeMap::new(),
        mutable: BTreeMap::new(),
        info: Contract::default(),
    };
    let mut seen = BTreeSet::new();
    for (name, ty) in &item.params {
        ensure!(seen.insert(name), "duplicate parameter {name}");
        if !item.task && item.needs.contains_key(name) {
            continue;
        }
        known(&program.records, ty)?;
        if let Some(v) = item.defaults.get(name) {
            validate(&program.records, ty, &mut v.clone(), name)?;
        }
        c.bind(name, ty.clone())?;
    }
    for (line, s) in &item.body {
        c.statement(*line, s, false)
            .map_err(|e| crate::diagnostic::at(e, *line))?;
    }
    let ty = if let Some(ty) = &item.returns {
        c.expect(&item.result, ty)
            .with_context(|| format!("{} must return {}", item.name, ty.name()))
            .map_err(|e| crate::diagnostic::at(e, item.line))?;
        ty.clone()
    } else {
        let actual = c
            .expr(&item.result, false)
            .map_err(|e| crate::diagnostic::at(e, item.line))?;
        let mut all = actual.clone();
        for (_, ty) in &c.early {
            all = join(&program.records, &all, ty).with_context(|| {
                format!(
                    "{} must return {} on every path, got {}",
                    item.name,
                    actual.name(),
                    ty.name()
                )
            })?;
        }
        for (expr, ty) in c.early.iter().chain([&(&item.result, actual)]) {
            fits(&program.records, expr, ty, &all)
                .with_context(|| format!("{} must return {}", item.name, all.name()))?;
        }
        all
    };
    if !item.task {
        for error in &c.info.errors {
            ensure!(
                item.throws.contains(*error),
                "{} must declare throws {error}",
                item.name
            );
        }
        if c.kernel {
            c.info.kernels.insert(item.name.clone());
        } else {
            c.info.interpreted.insert(item.name.clone());
        }
    }
    item.slots.get_or_init(|| c.slots);
    let summary = Summary {
        ensure_lines: c.info.ensure_lines,
        parallel: c.info.parallel,
        targets: c.info.targets,
        result: ty,
        uses: c.info.uses,
        errors: c.info.errors,
        kernels: c.info.kernels,
        interpreted: c.info.interpreted,
    };
    analysis.active.remove(&item.name);
    analysis.done.insert(item.name.clone(), summary.clone());
    Ok(summary)
}

pub fn check(program: &Program) -> Result<(&Item, Ty, Contract)> {
    analyze_program(program, false)
}
pub fn analyze_program(program: &Program, inspect: bool) -> Result<(&Item, Ty, Contract)> {
    analyze_with_options(program, inspect, false)
}
pub fn planned(program: &Program) -> Result<(&Item, Ty, Contract)> {
    analyze_with_options(program, false, true)
}
fn analyze_with_options(
    program: &Program,
    inspect: bool,
    planning: bool,
) -> Result<(&Item, Ty, Contract)> {
    let mut names = BTreeSet::new();
    let mut selected = None;
    for (_, kind) in crate::catalog::handles() {
        ensure!(
            !program.records.contains_key(kind) && !program.records.variants.contains_key(kind),
            "reserved handle type {kind}"
        );
    }
    for fields in program.records.values() {
        for (ty, default) in fields.values() {
            known(&program.records, ty)?;
            if let Some(v) = default {
                validate(&program.records, ty, &mut v.clone(), "default")?;
            }
        }
    }
    for cases in program.records.variants.values() {
        for (_, ty) in cases.values().flatten() {
            known(&program.records, ty)?;
        }
    }
    let mut analysis = Analysis {
        planning,
        loops: inspect.then(Vec::new),
        ..Default::default()
    };
    for item in &program.items {
        ensure!(
            names.insert(&item.name) && program.records.constructor(&item.name).is_none(),
            "duplicate declaration '{}'",
            item.name
        );
        for kind in item.needs.values() {
            ensure!(
                crate::catalog::handles().any(|h| h.1 == kind),
                "unsupported handle type {kind}"
            );
        }
        if item.task || program.items.len() == 1 {
            ensure!(selected.is_none(), "expected one entry task");
            ensure!(
                item.task || item.needs.is_empty(),
                "handle parameters require a calling task"
            );
            selected = Some(item);
        }
    }
    for item in &program.items {
        analyze(program, item, &mut analysis)?;
    }
    let entry = selected.context("declare one task or a single function")?;
    let summary = analysis.done.remove(&entry.name).unwrap();
    let mut loops = analysis.loops.unwrap_or_default();
    loops.sort_by_key(|row| row.0);
    let loops = loops.into_iter().filter(|(_,name,_)| name==&entry.name || summary.interpreted.contains(name) || summary.kernels.contains(name))
        .map(|(line,function,mode)| serde_json::json!({"function":function,"line":line,"mode":mode})).collect();
    Ok((
        entry,
        summary.result,
        Contract {
            parallel: summary.parallel,
            ensure_lines: summary.ensure_lines,
            targets: summary.targets,
            loops,
            uses: summary.uses,
            errors: summary.errors,
            kernels: summary.kernels,
            interpreted: summary.interpreted,
            reductions: analysis.reductions,
            integer_reductions: analysis.integer_reductions,
            complete_search: analysis.complete_search,
        },
    ))
}
