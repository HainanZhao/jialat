use super::{repository, Data, Host, Trace};
use crate::{
    check, json, limits,
    mcp::Reply,
    module, parallel, privacy,
    syntax::{Arguments, Expr, ReadCall, Records, Ty},
    toolkit,
};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;

enum Job<'a> {
    File(String, Option<&'a Ty>),
    Web(String, Option<&'a Ty>),
    Module(&'a str, &'static module::Method, Value),
}

impl Job<'_> {
    fn origin(&self) -> Trace {
        match self {
            Self::File(path, None) if privacy::is_source(path) => Trace::Source,
            _ => Trace::Plain,
        }
    }
}

fn decode(records: &Records, ty: &Ty, text: &str) -> Result<Value> {
    let mut value = json::parse(text.as_bytes()).context("invalid JSON response")?;
    privacy::value(&value)?;
    check::validate(records, ty, &mut value, "$")?;
    privacy::value(&value)?;
    Ok(value)
}

impl Host<'_> {
    pub(super) fn module_inputs(
        &mut self,
        spec: &module::Method,
        args: &Arguments,
    ) -> Result<Value> {
        let mut inputs = json!({});
        let mut origins = BTreeMap::new();
        for ((_, arg), i) in args
            .iter()
            .zip(crate::syntax::positions(args, &spec.params)?)
        {
            let (name, ty) = &spec.params[i];
            let data = self.eval(arg)?;
            origins.insert(name.clone(), data.trace());
            let mut v = data.value();
            check::validate(&self.program.records, ty, &mut v, "module input")?;
            inputs[name] = v;
        }
        Trace::fields(origins).value(&inputs)?;
        Ok(inputs)
    }

    pub(super) fn parallel(&mut self, fields: &[(String, Expr)]) -> Result<Data> {
        let mut jobs = Vec::new();
        let mut origins = BTreeMap::new();
        for (key, value) in fields {
            let job = self.prepare_job(value)?;
            origins.insert(key.clone(), job.origin());
            jobs.push(job);
        }
        let results = self.run_jobs(
            &jobs,
            self.grants.workers.unwrap_or(4),
            Reply::require_value,
        )?;
        let obj = fields
            .iter()
            .zip(results)
            .map(|((name, _), value)| (name.clone(), value))
            .collect();
        Ok(Data::tagged(Value::Object(obj), Trace::fields(origins)))
    }

    pub(super) fn parallel_map(
        &mut self,
        values: Data,
        workers: i64,
        name: &str,
        body: &Expr,
    ) -> Result<Data> {
        ensure!(
            (1..=8).contains(&workers),
            "parallelMap expects 1 to 8 workers"
        );
        ensure!(
            values.len() <= 64,
            "parallelMap accepts up to 64 items per group"
        );
        let (call, handlers) = match body {
            Expr::Attempt(call, arms) => (call.as_ref(), Some(arms)),
            _ => (body, None),
        };
        let mut jobs = Vec::with_capacity(values.len());
        for i in 0..values.len() {
            self.tick()?;
            self.env.insert(name, values.at(i)?);
            let job = self.prepare_job(call);
            self.env.remove(name);
            jobs.push(job?);
        }
        let limit = (workers as usize).min(self.grants.workers.unwrap_or(4));
        if let Some(arms) = handlers {
            // Join the entire group before evaluating any user expression.
            // A terminal failure prevents every handler from running.
            let replies = self.run_jobs(&jobs, limit, Ok)?;
            return Data::list(replies.into_iter().enumerate().map(|(i, reply)| {
                let (tag, payload) = match reply {
                    Reply::Value(value) => ("Ok", value),
                    Reply::ToolError => (
                        "Err",
                        json!({"code":"ModuleError","message":"MCP tool failed"}),
                    ),
                };
                let arm = arms
                    .iter()
                    .find(|arm| arm.tag == tag)
                    .context("missing result case")?;
                let binding = &arm.names[0];
                self.env.insert(name, values.at(i)?);
                self.env.insert(binding, payload.into());
                let result = self.eval(&arm.value);
                self.env.remove(binding);
                self.env.remove(name);
                result
            }));
        }
        let rows = self.run_jobs(&jobs, limit, Reply::require_value)?;
        let origins = Trace::items(jobs.iter().map(Job::origin).collect());
        Ok(Data::tagged(Value::Array(rows), origins))
    }

    fn prepare_job<'a>(&mut self, value: &'a Expr) -> Result<Job<'a>> {
        Ok(match value.parallel_call()? {
            ReadCall::Read(name, arg, ty) => {
                let path = self.eval(arg)?.text().to_owned();
                if self.entry.needs[name] == "Web" {
                    self.grants
                        .web
                        .as_ref()
                        .context("missing web grant")?
                        .url(&path)?;
                    Job::Web(path, ty)
                } else {
                    toolkit::checked_parts(&path)?;
                    Job::File(path, ty)
                }
            }
            ReadCall::Module(name, op, args) => {
                let spec = module::for_kind(&self.entry.needs[name])
                    .and_then(|m| m.methods.get(op))
                    .context("missing module method")?;
                let inputs = self.module_inputs(spec, args)?;
                json::bounded(&inputs, 256 * 1024)?;
                Job::Module(op, spec, inputs)
            }
        })
    }

    fn run_jobs<T: Send>(
        &mut self,
        jobs: &[Job<'_>],
        workers: usize,
        resolve: impl Fn(Reply) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        let launches = jobs
            .iter()
            .filter(|job| matches!(job, Job::Module(..)))
            .count();
        limits::checkpoint();
        ensure!(
            launches <= limits::launches_left(),
            "external process budget exhausted"
        );
        self.grants.calls_left = self
            .grants
            .calls_left
            .checked_sub(jobs.len())
            .context("toolkit call budget exhausted")?;
        let records = &self.program.records;
        let root = self.grants.root.as_ref();
        let pinned = self.grants.pinned.as_ref();
        let web = self.grants.web.as_ref();
        let mcp = self.grants.mcp.as_ref();
        let results = parallel::run(jobs.len(), workers, |index, call| {
            let value = match &jobs[index] {
                Job::File(path, ty) => {
                    let doc = repository::read_file(
                        root.context("missing repository grant")?,
                        pinned,
                        path,
                    )?;
                    match ty {
                        Some(ty) => decode(records, ty, doc["text"].as_str().unwrap()),
                        None => Ok(doc),
                    }
                }
                Job::Web(route, ty) => {
                    let text = web
                        .context("missing web grant")?
                        .parallel_read(route, call)?;
                    match ty {
                        Some(ty) => decode(records, ty, &text),
                        None => Ok(Value::String(text)),
                    }
                }
                Job::Module(op, spec, inputs) => {
                    let reply = mcp.context("missing module grant")?.call(
                        op,
                        spec,
                        inputs.clone(),
                        Some(call.clone()),
                    )?;
                    let Reply::Value(mut value) = reply else {
                        let result = resolve(Reply::ToolError)?;
                        call.tool_error();
                        return Ok(result);
                    };
                    privacy::external_value(&value)?;
                    check::validate(records, &spec.result, &mut value, "module response")
                        .map_err(|_| anyhow::anyhow!("invalid module result shape"))?;
                    Ok(value)
                }
            }?;
            resolve(Reply::Value(value))
        });
        for job in jobs.iter().take(parallel::started()) {
            let (owner, op) = match job {
                Job::File(..) => ("ReadDir", "read"),
                Job::Web(..) => ("Web", "read"),
                Job::Module(op, ..) => (module::current().unwrap().name.as_str(), *op),
            };
            crate::control::note(&self.grants.audit, owner, op);
        }
        results
    }
}
