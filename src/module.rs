// One immutable, host-supplied contract per CLI invocation. Only the separate
// MCP binding knows the executable or provider tool names.
use crate::{
    catalog, check, permissions, privacy,
    syntax::{Fields, Records, Ty},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, io::Read, sync::OnceLock};

static MODULE: OnceLock<Module> = OnceLock::new();

pub struct Method {
    pub params: Vec<(String, Ty)>,
    pub result: Ty,
    pub input_schema: Value,
    pub output_schema: Value,
}

pub struct Module {
    pub name: String,
    pub alias: String,
    version: String,
    pub hash: String,
    records: BTreeMap<String, Fields>,
    pub methods: BTreeMap<String, Method>,
}

pub fn current() -> Option<&'static Module> {
    MODULE.get()
}

pub fn for_kind(kind: &str) -> Option<&'static Module> {
    current().filter(|m| m.name == kind)
}

pub fn load(path: &str) -> Result<&'static Module> {
    let (spec, hash) = read(path)?;
    let module = Module::parse(&spec, hash)?;
    ensure!(MODULE.set(module).is_ok(), "only one module may be bound");
    Ok(current().unwrap())
}

pub fn read(path: &str) -> Result<(Value, String)> {
    privacy::path(path)?;
    let path = std::path::Path::new(path);
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected regular module or binding file"
    );
    let mut raw = String::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_string(&mut raw)?;
    ensure!(raw.len() <= 65536, "module or binding exceeds 64 KiB");
    privacy::text(&raw)?;
    let value = crate::json::parse(raw.as_bytes()).context("invalid module or binding JSON")?;
    privacy::value(&value)?;
    Ok((value, permissions::fingerprint(&raw)))
}

pub fn closed<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>> {
    let obj = v.as_object().context("expected object")?;
    ensure!(
        obj.len() == keys.len() && keys.iter().all(|k| obj.contains_key(*k)),
        "unexpected or missing contract fields"
    );
    Ok(obj)
}

pub(crate) fn ident(s: &str, upper: bool) -> Result<()> {
    ensure!(
        s.len() <= 64
            && s.starts_with(|c: char| if upper {
                c.is_ascii_uppercase()
            } else {
                c.is_ascii_lowercase()
            })
            && s.bytes().all(|c| c.is_ascii_alphanumeric())
            && !crate::syntax::keyword(s),
        "invalid module identifier"
    );
    Ok(())
}

fn fields(v: &Value, types: &Map<String, Value>) -> Result<Fields> {
    let obj = v.as_object().context("expected module fields")?;
    ensure!(obj.len() <= 64, "too many module fields");
    obj.iter()
        .map(|(key, val)| {
            ident(key, false)?;
            Ok((key.clone(), (ty(val, types)?, None)))
        })
        .collect()
}

fn ty(v: &Value, types: &Map<String, Value>) -> Result<Ty> {
    let mut name = v.as_str().context("expected module type")?;
    let mut depth = 0;
    while let Some(inner) = name.strip_suffix("[]") {
        depth += 1;
        ensure!(depth <= 16, "module array too deep");
        name = inner;
    }
    let mut kind = match name {
        "int" => Ty::Int,
        "bool" => Ty::Bool,
        "string" => Ty::String,
        _ if types.contains_key(name) => Ty::Record(name.into()),
        _ => bail!("unsupported module type"),
    };
    for _ in 0..depth {
        kind = kind.list();
    }
    Ok(kind)
}

struct Schemas<'a> {
    records: &'a BTreeMap<String, Fields>,
    left: usize,
}

impl Schemas<'_> {
    fn schema(&mut self, kind: &Ty, depth: usize) -> Result<Value> {
        ensure!(
            depth <= 24 && self.left > 0,
            "recursive or oversized module schema"
        );
        self.left -= 1;
        Ok(match kind {
            Ty::String => json!({"type":"string"}),
            Ty::Int => json!({"type":"integer"}),
            Ty::Bool => json!({"type":"boolean"}),
            Ty::List(t) => json!({"type":"array","items":self.schema(t,depth+1)?}),
            Ty::Record(n) => self.object(&self.records[n], depth + 1)?,
            _ => bail!("unsupported module type"),
        })
    }

    fn object(&mut self, fields: &Fields, depth: usize) -> Result<Value> {
        let mut properties = Map::new();
        for (k, (t, _)) in fields {
            properties.insert(k.clone(), self.schema(t, depth)?);
        }
        Ok(
            json!({"type":"object","properties":properties,"required":fields.keys().collect::<Vec<_>>(),"additionalProperties":false}),
        )
    }
}

impl Module {
    pub(crate) fn parse(spec: &Value, hash: String) -> Result<Self> {
        closed(spec, &["name", "version", "types", "methods"])?;
        let name = spec["name"].as_str().context("missing module name")?;
        ident(name, true)?;
        let alias = format!("{}{}", name[..1].to_ascii_lowercase(), &name[1..]);
        ident(&alias, false)?;
        ensure!(
            !matches!(alias.as_str(), "json" | "text" | "none")
                && !catalog::HANDLES.iter().any(|(k, _)| *k == alias),
            "reserved module alias"
        );
        let version = spec["version"].as_str().context("missing module version")?;
        ensure!(
            !version.trim().is_empty()
                && version.len() <= 64
                && !version.contains(char::is_control),
            "invalid module version"
        );
        let types = spec["types"].as_object().context("expected module types")?;
        let methods = spec["methods"]
            .as_object()
            .context("expected module methods")?;
        ensure!(
            types.len() <= 64 && (1..=256).contains(&methods.len()),
            "expected at most 64 records and 1 to 256 methods"
        );
        let mut reserved = Records::default();
        check::builtins(&mut reserved)?;
        for key in types.keys().map(String::as_str).chain([name]) {
            ident(key, true)?;
            ensure!(
                !reserved.contains_key(key)
                    && !matches!(
                        key,
                        "Document"
                            | "Json"
                            | "Hit"
                            | "IOError"
                            | "ModuleError"
                            | "DecodeError"
                            | "EncodeError"
                    )
                    && !catalog::HANDLES.iter().any(|(_, k)| *k == key),
                "reserved module type"
            );
        }
        ensure!(!types.contains_key(name), "module type conflict");
        let mut records = BTreeMap::new();
        for (k, v) in types {
            records.insert(k.clone(), fields(v, types)?);
        }
        let mut schemas = Schemas {
            records: &records,
            left: 4096,
        };
        for key in records.keys() {
            schemas.schema(&Ty::Record(key.clone()), 0)?;
        }
        let mut checked = BTreeMap::new();
        for (key, method) in methods {
            ident(key, false)?;
            closed(method, &["inputs", "returns"])?;
            let args = fields(&method["inputs"], types)?;
            let result = ty(&method["returns"], types)?;
            let input_schema = schemas.object(&args, 0)?;
            let output_schema = schemas.schema(&result, 0)?;
            let params = args.into_iter().map(|(k, (t, _))| (k, t)).collect();
            checked.insert(
                key.clone(),
                Method {
                    params,
                    result,
                    input_schema,
                    output_schema,
                },
            );
        }
        Ok(Self {
            name: name.into(),
            alias,
            version: version.into(),
            hash,
            records,
            methods: checked,
        })
    }

    pub fn install(&self, records: &mut Records) -> Result<()> {
        for (name, fields) in &self.records {
            ensure!(
                !records.variants.contains_key(name)
                    && records.constructor(name).is_none()
                    && records.insert(name.clone(), fields.clone()).is_none(),
                "module type conflict"
            );
        }
        Ok(())
    }
    pub fn info(&self) -> Value {
        json!({"name":self.name,"version":self.version,"hash":self.hash,"handle":self.alias})
    }
    pub fn discover(&self, filter: Option<&str>) -> Result<Value> {
        let mut methods = json!({});
        let mut used = vec![];
        for (name, method) in &self.methods {
            let key = format!("{}.{name}", self.alias);
            if filter.is_some_and(|q| {
                let full = format!("{}.{name}", self.name);
                !crate::catalog::matches(q, &[&self.name, &self.alias, &key, &full])
            }) {
                continue;
            }
            let params = method
                .params
                .iter()
                .map(|(k, t)| format!("{k}: {}", t.name()))
                .collect::<Vec<_>>()
                .join(", ");
            methods[&key] = json!(format!("({params}) -> {}", method.result.name()));
            used.extend(method.params.iter().map(|(_, t)| t).chain([&method.result]));
        }
        ensure!(methods != json!({}), "unknown module query");
        let mut records = Records::default();
        self.install(&mut records)?;
        let types = crate::catalog::types(&records, used);
        Ok(json!({"module":self.info(),"methods":methods,"types":types}))
    }
}
