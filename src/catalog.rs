// The parser, checker, grant validator and CLI share these signatures.
use crate::syntax::{Expr, Ty};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::LazyLock};

pub const HANDLES: &[(&str, &str)] = &[
    ("repo", "ReadDir"),
    ("out", "WriteDir"),
    ("git", "Git"),
    ("tool", "Tool"),
    ("project", "Project"),
    ("os", "OS"),
    ("remote", "SSH"),
    ("cron", "Cron"),
];
pub fn handles() -> impl Iterator<Item = (&'static str, &'static str)> {
    HANDLES
        .iter()
        .copied()
        .chain(crate::module::current().map(|m| (m.alias.as_str(), m.name.as_str())))
}
pub fn bindings() -> BTreeMap<String, String> {
    handles()
        .map(|(name, kind)| (name.into(), kind.into()))
        .collect()
}
pub struct Method {
    pub owner: &'static str,
    pub name: &'static str,
    pub args: Vec<(&'static str, Ty, Option<Expr>)>,
    pub result: Ty,
}
pub static METHODS: LazyLock<Vec<Method>> = LazyLock::new(|| {
    use Ty::*;
    let mut methods = vec![];
    let mut add = |owner, name, args, result| {
        methods.push(Method {
            owner,
            name,
            args,
            result,
        })
    };
    let rec = |n: &str| Record(n.into());
    let path = || ("path", String, None);
    let string = |key| (key, String, None);
    let pattern = || ("pattern", String, Some(Expr::Str("**/*".into())));
    let only = |name| vec![(name, String, None)];
    let dir = "ReadDir";
    add(dir, "read", vec![path()], Document);
    for (op, limit) in [("log", 20), ("failures", 3)] {
        add(
            dir,
            op,
            vec![
                path(),
                ("after", String, Some(Expr::Str("".into()))),
                ("limit", Int, Some(Expr::Int(limit))),
                ("finished", Bool, Some(Expr::Bool(false))),
            ],
            rec("LogPage"),
        );
    }
    add(dir, "stat", vec![path()], rec("FileStat"));
    add(dir, "exists", vec![path()], Bool);
    add(
        dir,
        "waitFile",
        vec![path(), ("minBytes", Int, Some(Expr::Int(0)))],
        Bool,
    );
    add(dir, "waitText", vec![path(), string("text")], Bool);
    add(
        dir,
        "list",
        vec![("path", String, Some(Expr::Str(".".into())))],
        rec("FileStat").list(),
    );
    add(
        dir,
        "files",
        vec![pattern(), ("minBytes", Int, Some(Expr::Int(0)))],
        rec("FileInfo").list(),
    );
    add(dir, "instructions", only("target"), rec("FileInfo").list());
    add(
        dir,
        "projects",
        vec![("under", String, Some(Expr::Str(".".into())))],
        rec("Manifest").list(),
    );
    add(
        dir,
        "lines",
        vec![path(), ("first", Int, None), ("last", Int, None)],
        rec("Excerpt"),
    );
    add(
        dir,
        "tail",
        vec![path(), ("count", Int, None)],
        rec("Excerpt"),
    );
    add(
        dir,
        "search",
        vec![
            string("text"),
            ("inFiles", String, Some(Expr::Str("**/*".into()))),
            ("regex", Bool, Some(Expr::Bool(false))),
        ],
        Hits,
    );
    add(
        "WriteDir",
        "writeJson",
        vec![path(), ("value", Json, None)],
        String,
    );
    add("WriteDir", "create", vec![path(), string("text")], String);
    add(
        "WriteDir",
        "copy",
        vec![("source", Document, None), path()],
        String,
    );
    for owner in ["OS", "SSH"] {
        add(owner, "info", vec![], rec("SystemInfo"));
        add(owner, "disk", vec![], rec("Disk"));
        add(owner, "memory", vec![], rec("Memory"));
        add(owner, "uptime", vec![], Int);
        add(owner, "cpuTemperature", vec![], rec("Temperature"));
    }
    for method in ["plan", "install"] {
        add("Cron", method, only("schedule"), rec("Schedule"));
    }
    for (method, result) in [("plan", "EditPlan"), ("propose", "Proposal")] {
        add(
            "Git",
            method,
            vec![path(), string("old"), string("replacement")],
            rec(result),
        );
    }
    add("Git", "withdraw", vec![], String);
    add("Git", "status", vec![], rec("Change").list());
    add("Git", "branch", vec![], String);
    add(
        "Git",
        "changed",
        vec![pattern(), ("untracked", Bool, Some(Expr::Bool(false)))],
        String.list(),
    );
    add(
        "Git",
        "diff",
        vec![
            ("path", String, Some(Expr::Str(".".into()))),
            ("staged", Bool, Some(Expr::Bool(false))),
        ],
        rec("Diff"),
    );
    add(
        "Git",
        "log",
        vec![("count", Int, Some(Expr::Int(5)))],
        rec("Commit").list(),
    );
    add("Tool", "run", vec![], rec("Run"));
    add(
        "Project",
        "verify",
        vec![("timeoutMs", Int, Some(Expr::Int(120000)))],
        rec("Verification"),
    );
    add(
        "Project",
        "test",
        vec![
            (
                "targets",
                Optional(Box::new(String.list())),
                Some(Expr::Null),
            ),
            ("timeoutMs", Int, Some(Expr::Int(120000))),
        ],
        rec("Tests"),
    );
    for name in ["contains", "startsWith", "endsWith"] {
        add("text", name, vec![string("value"), string("needle")], Bool)
    }
    add("text", "lines", only("value"), String.list());
    add(
        "text",
        "split",
        vec![string("value"), string("separator")],
        String.list(),
    );
    add(
        "text",
        "join",
        vec![("values", String.list(), None), string("separator")],
        String,
    );
    add("text", "trim", only("value"), String);
    add(
        "text",
        "replace",
        vec![string("value"), string("old"), string("new")],
        String,
    );
    add("text", "length", only("value"), Int);
    add("json", "encode", vec![("value", Json, None)], Json);
    add(
        "json",
        "at",
        vec![("data", Json, None), ("keys", String.list(), None)],
        Json,
    );
    add("json", "stringify", vec![("value", Json, None)], String);
    methods
});

// Every text function takes its subject first, so `s.split(",")` is another
// spelling of `text.split(s, ",")`. Return the count of remaining arguments.
pub fn text_method(name: &str) -> Option<usize> {
    find("text", name).map(|m| m.args.len() - 1)
}

pub fn find(owner: &str, name: &str) -> Option<&'static Method> {
    METHODS.iter().find(|m| m.owner == owner && m.name == name)
}

pub fn discover(filter: Option<&str>) -> Result<Value> {
    let mut out = json!({});
    for m in METHODS.iter() {
        let owner = m.owner;
        let name = m.name;
        let alias = HANDLES
            .iter()
            .find(|(_, kind)| *kind == owner)
            .map_or(owner, |p| p.0);
        if filter.is_some_and(|q| {
            q != owner
                && q != alias
                && q != format!("{owner}.{name}")
                && q != format!("{alias}.{name}")
        }) {
            continue;
        }
        let args = m
            .args
            .iter()
            .map(|(key, ty, default)| {
                let suffix = match default {
                    Some(Expr::Null) => " = null".into(),
                    Some(Expr::Str(s)) => format!(" = {s:?}"),
                    Some(Expr::Int(n)) => format!(" = {n}"),
                    Some(Expr::Bool(b)) => format!(" = {b}"),
                    _ => String::new(),
                };
                format!("{key}: {}{suffix}", ty.name())
            })
            .collect::<Vec<_>>()
            .join(", ");
        out[alias][name] = json!(format!("({args}) -> {}", m.result.name()));
    }
    for (alias, owner, name, sig) in [
        ("repo", "ReadDir", "json", "<T>(path: string) -> T"),
        ("json", "json", "decode", "<T>(text: string) -> T"),
    ] {
        if filter.is_none_or(|q| {
            q == owner
                || q == alias
                || q == format!("{owner}.{name}")
                || q == format!("{alias}.{name}")
        }) {
            out[alias][name] = json!(sig);
        }
    }
    ensure!(
        !out.as_object().unwrap().is_empty(),
        "unknown toolkit query"
    );
    Ok(out)
}
