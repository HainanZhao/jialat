//! Discover only host-selected methods. Reuse the runtime's exact schema
//! vocabulary so importing never silently drops a provider constraint.
use super::{module, normalize, process, Peer, Provider, Ticket, MAX_FRAME, VERSION};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader},
};

pub fn import(path: &str) -> Result<Value> {
    let (config, _) = module::read(path)?;
    module::closed(
        &config,
        &["name", "version", "protocolVersion", "providers"],
    )?;
    ensure!(
        config["protocolVersion"] == VERSION,
        "unsupported MCP protocol version"
    );
    let providers = Provider::list(&config["providers"])?;
    let mut selected = BTreeSet::new();
    for provider in &providers {
        ensure!(!provider.tools.is_empty(), "expected selected MCP tools");
        for method in provider.tools.keys() {
            ensure!(selected.insert(method), "ambiguous MCP route");
        }
    }
    ensure!(selected.len() <= 256, "too many module methods");
    let mut spec =
        json!({"name":config["name"],"version":config["version"],"methods":{},"types":{}});
    for provider in providers {
        let mut cmd = process::command(&provider.program);
        cmd.args(provider.args);
        let tools = process::exchange(cmd, 30000, move |input, output| {
            let mut peer = Peer {
                input,
                output: BufReader::new(output),
                ticket: Ticket::DiscoveryOnly,
                id: 0,
                remaining: 4 * MAX_FRAME,
            };
            let mut tools = Map::new();
            peer.list(|target, tool| {
                if let Some((name, _)) = provider.tools.iter().find(|(_, v)| *v == target) {
                    let mut input = tool["inputSchema"].take();
                    let mut output = tool["outputSchema"].take();
                    normalize(&mut input, 0)?;
                    normalize(&mut output, 0)?;
                    tools.insert(name.clone(), json!([input, output]));
                }
                Ok(())
            })?;
            drop(peer.input);
            ensure!(
                peer.output.fill_buf()?.is_empty(),
                "unexpected trailing MCP output"
            );
            ensure!(tools.len() == provider.tools.len(), "missing MCP tool");
            Ok(Value::Object(tools))
        })?;
        for (method, schemas) in tools.as_object().unwrap() {
            let types = spec["types"].as_object_mut().unwrap();
            let inputs = fields(&schemas[0], types)?;
            let returns = type_name(&schemas[1], types)?;
            spec["methods"][method] = json!({"inputs":inputs,"returns":returns});
        }
    }
    crate::privacy::external_value(&spec)?;
    module::Module::parse(&spec, String::new())?;
    Ok(spec)
}

fn fields(schema: &Value, types: &mut Map<String, Value>) -> Result<Value> {
    module::closed(
        schema,
        &["type", "properties", "required", "additionalProperties"],
    )?;
    let properties = schema["properties"]
        .as_object()
        .context("expected schema properties")?;
    ensure!(
        schema["type"] == "object"
            && schema["additionalProperties"] == false
            && schema["required"] == json!(properties.keys().collect::<Vec<_>>()),
        "expected closed record with all fields required"
    );
    let mut result = json!({});
    for (key, field) in properties {
        module::ident(key, false)?;
        result[key] = Value::String(type_name(field, types)?);
    }
    Ok(result)
}

fn type_name(schema: &Value, types: &mut Map<String, Value>) -> Result<String> {
    match schema["type"].as_str() {
        Some("object") => {
            let row = fields(schema, types)?;
            if let Some((key, _)) = types.iter().find(|(_, v)| **v == row) {
                return Ok(key.clone());
            }
            ensure!(types.len() < 64, "too many module records");
            let name = format!("McpRow{}", types.len() + 1);
            types.insert(name.clone(), row);
            Ok(name)
        }
        Some("array") => {
            module::closed(schema, &["type", "items"])?;
            Ok(format!("{}[]", type_name(&schema["items"], types)?))
        }
        primitive => {
            module::closed(schema, &["type"])?;
            Ok(match primitive {
                Some("integer") => "int",
                Some("boolean") => "bool",
                Some("string") => "string",
                _ => bail!("unsupported MCP schema type"),
            }
            .into())
        }
    }
}
