// The parser, checker, grant validator and CLI share these signatures.
use crate::syntax::{Expr, Ty};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::LazyLock};

pub const HANDLES: &[(&str, &str)] = &[
    ("stdin", "Stdin"),
    ("web", "Web"),
    ("repo", "ReadDir"),
    ("out", "WriteDir"),
    ("git", "Git"),
    ("tool", "Tool"),
    ("output", "RetainedOutput"),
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Pure,
    Read,
    Change,
    Run,
    Contact,
}

// The transport effect (e.g. contact) remains visible even for a reviewed read.
// Repeatability describes side effects, never a grant to replay a request.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectContract {
    #[default]
    Unknown,
    Read,
    RepeatableRead,
    Change,
}

impl EffectContract {
    pub fn is_read(self) -> bool {
        matches!(self, Self::Read | Self::RepeatableRead)
    }
}

pub fn effect_contracts<'a>(
    required: &'a crate::permissions::Policy,
    binding: Option<&crate::mcp::Binding>,
) -> BTreeMap<&'a str, EffectContract> {
    required
        .iter()
        .map(|key| {
            let contract = match by_permission(key).map(|m| m.effect) {
                Some(Effect::Pure | Effect::Read) => EffectContract::RepeatableRead,
                Some(Effect::Change) => EffectContract::Change,
                Some(Effect::Run | Effect::Contact) => EffectContract::Unknown,
                None => binding.map(|b| b.effect(key)).unwrap_or_default(),
            };
            (key.as_str(), contract)
        })
        .collect()
}

impl Effect {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pure => "pure",
            Self::Read => "read",
            Self::Change => "change",
            Self::Run => "run",
            Self::Contact => "contact",
        }
    }
}

pub struct Method {
    pub owner: &'static str,
    pub name: &'static str,
    pub args: Vec<(&'static str, Ty, Option<Expr>)>,
    pub result: Ty,
    pub effect: Effect,
    pub output_path: Option<(&'static str, usize)>,
}

impl Method {
    pub fn isolated_read(&self) -> bool {
        self.owner == "ReadDir" && self.effect == Effect::Read
    }
}

pub static METHODS: LazyLock<Vec<Method>> = LazyLock::new(|| {
    use Ty::*;
    let mut methods = vec![];
    let mut add = |owner, name, args, result| {
        let (effect, output_path) = match (owner, name) {
            ("text" | "json", _) => (Effect::Pure, None),
            ("Stdin", "text" | "csv" | "jsonl") => (Effect::Read, None),
            ("Web", "read" | "fetchAll") => (Effect::Contact, None),
            (
                "ReadDir",
                "read" | "lines" | "tail" | "log" | "failures" | "search" | "list" | "files"
                | "stat" | "exists" | "waitFile" | "waitText" | "instructions" | "projects",
            )
            | ("Git", "status" | "changed" | "branch" | "log" | "diff" | "plan")
            | ("OS", "info" | "disk" | "memory" | "uptime" | "cpuTemperature")
            | ("Cron", "plan")
            | ("RetainedOutput", "read") => (Effect::Read, None),
            ("WriteDir", "writeJson") => (Effect::Change, Some(("out.writeJson", 0))),
            ("WriteDir", "create") => (Effect::Change, Some(("out.create", 0))),
            ("WriteDir", "copy") => (Effect::Change, Some(("out.copy", 1))),
            ("Git", "propose" | "withdraw" | "apply" | "undo") | ("Cron", "install") => {
                (Effect::Change, None)
            }
            ("Tool", "run" | "capture") | ("Project", "test" | "verify") => (Effect::Run, None),
            ("SSH", "info" | "disk" | "memory" | "uptime" | "cpuTemperature") => {
                (Effect::Contact, None)
            }
            _ => panic!("missing effect for {owner}.{name}"),
        };
        methods.push(Method {
            owner,
            name,
            args,
            result,
            effect,
            output_path,
        })
    };
    let rec = |n: &str| Record(n.into());
    let path = || ("path", String, None);
    let string = |key| (key, String, None);
    let pattern = || ("pattern", String, Some(Expr::Str("**/*".into())));
    let only = |name| vec![(name, String, None)];
    add("Stdin", "text", vec![], String);
    add("Stdin", "csv", vec![], String.list().list());
    add("Stdin", "jsonl", vec![], Json.list());
    add("Web", "read", only("route"), String);
    add(
        "Web",
        "fetchAll",
        vec![
            ("routes", String.list(), None),
            ("workers", Int, Some(Expr::Int(4))),
        ],
        Json.list(),
    );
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
            vec![
                path(),
                string("old"),
                string("replacement"),
                ("also", rec("FileEdit").list(), Some(Expr::List(vec![]))),
            ],
            rec(result),
        );
    }
    add("Git", "withdraw", vec![], String);
    add("Git", "apply", vec![], rec("AppliedEdit"));
    add("Git", "undo", vec![], String);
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
    add("Tool", "capture", vec![], rec("Capture"));
    add(
        "RetainedOutput",
        "read",
        vec![("first", Int, None), ("count", Int, None)],
        rec("OutputPage"),
    );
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
    add("text", "words", only("value"), String.list());
    add(
        "text",
        "matchLines",
        vec![string("value"), string("pattern")],
        String.list(),
    );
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

pub fn by_permission(key: &str) -> Option<&'static Method> {
    let (handle, name) = key.split_once('.')?;
    let (_, owner) = HANDLES.iter().find(|(alias, _)| *alias == handle)?;
    find(owner, name)
}

pub fn isolated_read(key: &str) -> bool {
    by_permission(key).is_some_and(Method::isolated_read)
}

pub fn effect(key: &str) -> Effect {
    by_permission(key).map_or(Effect::Contact, |spec| spec.effect)
}

// Describe every record a signature can return, so a caller never has to
// guess field names.
pub fn types<'a>(
    records: &crate::syntax::Records,
    roots: impl IntoIterator<Item = &'a Ty>,
) -> Value {
    let mut out = serde_json::Map::new();
    let mut queue: Vec<Ty> = roots.into_iter().cloned().collect();
    let list = |fields: Vec<(&String, &Ty)>| {
        let fields: Vec<_> = fields
            .iter()
            .map(|(k, t)| format!("{k}: {}", t.name()))
            .collect();
        format!("{{ {} }}", fields.join(", "))
    };
    while let Some(ty) = queue.pop() {
        let name = match ty {
            Ty::Optional(t) | Ty::List(t) => {
                queue.push(*t);
                continue;
            }
            Ty::Map(k, v) => {
                queue.extend([*k, *v]);
                continue;
            }
            Ty::Document => {
                out.insert("Document".into(), json!("{ path: string, text: string }"));
                continue;
            }
            Ty::Hits => {
                out.insert(
                    "Search".into(),
                    json!("one Hit per occurrence, count() requires a complete search (summary: SearchSummary, skipped: SearchSkip[], hiddenPaths: int)"),
                );
                queue.push(Ty::Record("Hit".into()));
                queue.push(Ty::Record("SearchSkip".into()));
                queue.push(Ty::Record("SearchSummary".into()));
                continue;
            }
            Ty::Record(name) => name,
            _ => continue,
        };
        if out.contains_key(&name) {
            continue;
        }
        let shape = if let Some(fields) = records.get(&name) {
            queue.extend(fields.values().map(|(t, _)| t.clone()));
            list(fields.iter().map(|(k, (t, _))| (k, t)).collect())
        } else if let Some(cases) = records.variants.get(&name) {
            let literal = records.is_literal(&name);
            let cases: Vec<_> = cases
                .iter()
                .map(|(tag, fields)| {
                    queue.extend(fields.iter().map(|(_, t)| t.clone()));
                    if literal {
                        format!("{tag:?}")
                    } else {
                        format!(
                            "{tag} {}",
                            list(fields.iter().map(|(k, t)| (k, t)).collect())
                        )
                    }
                })
                .collect();
            cases.join(" | ")
        } else {
            continue;
        };
        out.insert(name, json!(shape));
    }
    Value::Object(out)
}

// A query lists handles or methods, separated by commas as in `--allow`.
pub fn matches(query: &str, names: &[&str]) -> bool {
    query.split(',').any(|q| names.contains(&q.trim()))
}

pub fn discover(filter: Option<&str>) -> Result<Value> {
    let mut records = crate::syntax::Records::default();
    crate::check::builtins(&mut records)?;
    let mut named = vec![];
    let mut out = json!({});
    let mut used = vec![];
    for m in METHODS.iter() {
        let owner = m.owner;
        let name = m.name;
        let alias = HANDLES
            .iter()
            .find(|(_, kind)| *kind == owner)
            .map_or(owner, |p| p.0);
        let names = [
            owner,
            alias,
            &format!("{owner}.{name}"),
            &format!("{alias}.{name}"),
        ];
        if filter.is_some_and(|q| !matches(q, &names)) {
            continue;
        }
        let args = m
            .args
            .iter()
            .map(|(key, ty, default)| {
                let suffix = match default {
                    Some(Expr::Null) => " = null".into(),
                    Some(Expr::List(_)) => " = []".into(),
                    Some(Expr::Str(s)) => format!(" = {s:?}"),
                    Some(Expr::Int(n)) => format!(" = {n}"),
                    Some(Expr::Bool(b)) => format!(" = {b}"),
                    _ => String::new(),
                };
                format!("{key}: {}{suffix}", ty.name())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let status = if matches!(owner, "SSH" | "Cron" | "RetainedOutput")
            || matches!(name, "cpuTemperature" | "capture" | "apply" | "undo")
        {
            " [experimental]"
        } else {
            ""
        };
        out[alias][name] = json!(format!("({args}) -> {}{status}", m.result.name()));
        if matches!((owner, name), ("Stdin", "jsonl") | ("Web", "fetchAll")) {
            out[alias][name] = json!(format!("<T>({args}) -> T[]"));
        }
        used.extend(m.args.iter().map(|(_, ty, _)| ty).chain([&m.result]));
    }
    for (alias, owner, name, sig) in [
        ("repo", "ReadDir", "json", "<T>(path: string) -> T"),
        ("stdin", "Stdin", "json", "<T>() -> T"),
        ("web", "Web", "json", "<T>(route: string) -> T"),
        ("json", "json", "decode", "<T>(text: string) -> T"),
    ] {
        let names = [
            owner,
            alias,
            &format!("{owner}.{name}"),
            &format!("{alias}.{name}"),
        ];
        if filter.is_none_or(|q| matches(q, &names)) {
            out[alias][name] = json!(sig);
        }
    }
    if let Some(query) = filter {
        for part in query.split(',').map(str::trim) {
            let known = METHODS.iter().any(|m| {
                let alias = HANDLES
                    .iter()
                    .find(|h| h.1 == m.owner)
                    .map_or(m.owner, |h| h.0);
                [m.owner, alias]
                    .iter()
                    .any(|h| part == *h || part.strip_prefix(h) == Some(&format!(".{}", m.name)))
            }) || matches!(
                part,
                "repo.json"
                    | "ReadDir.json"
                    | "json.decode"
                    | "stdin.json"
                    | "Stdin.json"
                    | "web.json"
                    | "Web.json"
            );
            if !known {
                ensure!(
                    records.contains_key(part) || records.variants.contains_key(part),
                    "unknown toolkit query '{part}'"
                );
                named.push(Ty::Record(part.to_owned()));
            }
        }
    }
    if filter.is_none() {
        // Every record at once would not fit the output limit.
        out["types"] = json!("run `jialat tools NAME,...` to list record fields");
        return Ok(out);
    }
    used.extend(&named);
    let types = types(&records, used);
    if types != json!({}) {
        out["types"] = types;
    }
    Ok(out)
}

pub fn index(filter: Option<&str>) -> Result<Value> {
    let mut data = discover(filter)?;
    let groups = data.as_object_mut().unwrap();
    groups.remove("types");
    ensure!(!groups.is_empty(), "use tools NAME for record fields");
    for methods in groups.values_mut() {
        let names = methods
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        *methods = Value::String(names.join(" "));
    }
    Ok(data)
}

pub fn granted(allow: &str) -> Result<Value> {
    crate::permissions::check_host(Some(allow), &Default::default())?;
    let mut filter = String::from("text,json");
    if allow != "none" {
        for name in allow.split(',') {
            let name = if name.contains('.') {
                name.to_owned()
            } else {
                format!("repo.{name}")
            };
            filter.push(',');
            filter.push_str(&name);
            if name == "repo.read" {
                filter.push_str(",repo.json");
            } else if name == "stdin.text" {
                filter.push_str(",stdin.json");
            } else if name == "web.read" {
                filter.push_str(",web.json");
            }
        }
    }
    index(Some(&filter))
}
