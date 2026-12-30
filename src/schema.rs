// Emit independent JSON Schema documents. Named types refer to local
// definitions so a shared or recursive record never expands without bound.
use crate::syntax::{Item, Records, Ty};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn object(properties: Value, required: Vec<String>) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn describe(ty: &Ty, pending: &mut BTreeSet<String>) -> Value {
    match ty {
        Ty::Int => json!({"type":"integer","minimum":i64::MIN,"maximum":i64::MAX}),
        Ty::Float => json!({"type":"number"}),
        Ty::String => json!({"type":"string"}),
        Ty::Bool => json!({"type":"boolean"}),
        Ty::Null => json!({"type":"null"}),
        Ty::Json => json!({}),
        Ty::Array => json!({"type":"array","items":{"type":"number"}}),
        Ty::Map(key, item) => {
            let mut schema = json!({"type":"object","additionalProperties":describe(item,pending)});
            if **key == Ty::Int {
                schema["propertyNames"] = json!({"pattern":"^(0|-?[1-9][0-9]{0,18})$","description":"Canonical signed 64-bit integer"});
            }
            schema
        }
        Ty::List(item) => json!({"type":"array","items":describe(item,pending)}),
        Ty::Optional(inner) => json!({"anyOf":[describe(inner,pending),{"type":"null"}]}),
        Ty::Record(name) => {
            pending.insert(name.clone());
            json!({"$ref":format!("#/$defs/{name}")})
        }
        Ty::Output(fields) => {
            let mut props = json!({});
            for (name, ty) in fields {
                props[name] = describe(ty, pending);
            }
            object(props, fields.keys().cloned().collect())
        }
        Ty::Document => object(
            json!({"path":{"type":"string"},"text":{"type":"string"},"redactions":{"type":"integer"}}),
            vec!["path".into(), "text".into(), "redactions".into()],
        ),
        Ty::Hits => json!({"type":"object","required":["total","truncated","hits","binarySkipped"],
            "properties":{"total":{"type":"integer"},"truncated":{"type":"boolean"},
            "hits":{"type":"array","items":{"type":"object"}},"binarySkipped":{"type":"integer"},
            "invalidUtf8Skipped":{"type":"integer"},"sensitiveSkipped":{"type":"integer"},"redactions":{"type":"integer"}},"additionalProperties":false}),
    }
}

// Compact tables are transport values. Their columns and groups carry
// scalar fields, and callers can reconstruct the typed rows in order.
fn tables() -> [Value; 2] {
    let scalar = json!({"type":["string","number","boolean","null"]});
    let columns = json!({"type":"array","items":{"type":"string"},"uniqueItems":true});
    let rows = json!({"type":"array","items":{"type":"array","items":scalar}});
    let group = json!({"type":"object","required":["fields","rows"],"additionalProperties":false,
        "properties":{"fields":{"type":"object","additionalProperties":scalar},"rows":rows}});
    [
        json!({"type":"object","required":["columns","rows"],"additionalProperties":false,
            "properties":{"columns":columns,"rows":rows}}),
        json!({"type":"object","required":["columns","groups"],"additionalProperties":false,
            "properties":{"columns":columns,"groups":{"type":"array","items":group}}}),
    ]
}

fn wire(ty: &Ty, pending: &mut BTreeSet<String>, compact: bool, top: bool) -> Value {
    match ty {
        Ty::Optional(inner) => {
            json!({"anyOf":[wire(inner,pending,compact,top),{"type":"null"}]})
        }
        Ty::Output(fields) => {
            let mut props = json!({});
            for (name, ty) in fields {
                props[name] = wire(ty, pending, compact, false);
            }
            object(props, fields.keys().cloned().collect())
        }
        Ty::List(_) | Ty::Array if top => {
            let full = describe(ty, pending);
            let items = if compact {
                let [table, grouped] = tables();
                json!({"oneOf":[full,table,grouped]})
            } else {
                full.clone()
            };
            let preview = json!({"type":"object","required":["total","truncated","items"],
            "additionalProperties":false,"properties":{
                "total":{"type":"integer","minimum":0},"truncated":{"const":true},"items":items
            }});
            let mut alternatives = vec![full, preview];
            if compact {
                alternatives.extend(tables());
            }
            json!({"oneOf":alternatives})
        }
        Ty::Hits if compact => {
            let mut value = describe(ty, pending);
            let [table, grouped] = tables();
            let hits = &mut value["properties"]["hits"];
            *hits = json!({"oneOf":[hits,table,grouped]});
            value
        }
        _ => describe(ty, pending),
    }
}

fn document(
    mut schema: Value,
    mut pending: BTreeSet<String>,
    records: &Records,
    input: bool,
) -> Value {
    schema["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    let mut definitions = json!({});
    while let Some(name) = pending.pop_first() {
        if definitions.get(&name).is_some() {
            continue;
        }
        let definition = if records.is_literal(&name) {
            json!({"type":"string","enum":records.variants[&name].keys().collect::<Vec<_>>()})
        } else if let Some(cases) = records.variants.get(&name) {
            let mut options = vec![];
            for (tag, fields) in cases {
                let mut props = json!({"kind":{"const":tag}});
                let mut required = vec!["kind".into()];
                for (key, ty) in fields {
                    props[key] = describe(ty, &mut pending);
                    required.push(key.clone());
                }
                options.push(object(props, required));
            }
            json!({"oneOf":options})
        } else {
            let mut props = json!({});
            let mut required = vec![];
            for (key, (ty, default)) in &records[&name] {
                props[key] = describe(ty, &mut pending);
                if let Some(value) = default {
                    props[key]["default"] = value.clone();
                }
                if !input || default.is_none() {
                    required.push(key.clone());
                }
            }
            object(props, required)
        };
        if name == "Run" {
            let omitted = json!({"type":["integer","null"],"minimum":0});
            let mut summary = object(
                json!({"exitCode":{"type":"integer"},"timedOut":{"type":"boolean"},
                "complete":{"type":"boolean"},"stdoutOmittedBytes":omitted,"stderrOmittedBytes":omitted}),
                [
                    "exitCode",
                    "timedOut",
                    "complete",
                    "stdoutOmittedBytes",
                    "stderrOmittedBytes",
                ]
                .map(String::from)
                .to_vec(),
            );
            let mut full = definition;
            full["properties"]["complete"] = json!({"const":true});
            if input {
                summary["properties"]["complete"] = json!({"const":false});
            }
            definitions[&name] = json!({"oneOf":[full,summary]});
        } else {
            definitions[&name] = definition;
        }
    }
    if definitions != json!({}) {
        schema["$defs"] = definitions;
    }
    schema
}

pub fn task(entry: &Item, result: &Ty, records: &Records, compact: bool, exact: bool) -> Value {
    let mut pending = BTreeSet::new();
    let mut props = json!({});
    let mut required = vec![];
    for (name, ty) in &entry.params {
        props[name] = describe(ty, &mut pending);
        if let Some(value) = entry.defaults.get(name) {
            props[name]["default"] = value.clone();
        } else {
            required.push(name.clone());
        }
    }
    let input = document(object(props, required), pending, records, true);
    let mut pending = BTreeSet::new();
    let schema = if exact {
        describe(result, &mut pending)
    } else {
        wire(result, &mut pending, compact, true)
    };
    let output = document(schema, pending, records, false);
    json!({"entry":entry.name,"inputSchema":input,"outputSchema":output})
}
