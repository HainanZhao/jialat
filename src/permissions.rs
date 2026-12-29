// Policy keys are the public toolkit names. Local handle aliases can never
// turn a grant for os.info into authority to run remote.info.
use crate::{catalog, check::Contract, syntax::Item};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub type Policy = BTreeSet<String>;

pub fn fingerprint(source: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(source.as_bytes()))
}

fn validate(key: &str) -> Result<()> {
    let (alias, method) = key.split_once('.').context("expected handle.method")?;
    let valid = catalog::handles().any(|(name, kind)| {
        name == alias
            && (catalog::find(kind, method).is_some()
                || crate::module::for_kind(kind).is_some_and(|m| m.methods.contains_key(method)))
    });
    ensure!(valid, "unknown permission '{key}'");
    Ok(())
}

pub fn required(entry: &Item, contract: &Contract) -> Result<Policy> {
    let mut required = Policy::new();
    for (name, methods) in &contract.uses {
        let kind = &entry.needs[name];
        let (alias, _) = catalog::handles()
            .find(|(_, ty)| *ty == kind)
            .context("unknown resource type")?;
        for method in methods {
            let key = format!("{alias}.{method}");
            validate(&key)?;
            required.insert(key);
        }
    }
    Ok(required)
}

pub fn check_header(declared: Option<&Policy>, required: &Policy, strict: bool) -> Result<()> {
    let Some(declared) = declared else {
        ensure!(!strict, "missing permissions header");
        return Ok(());
    };
    // Name the whole correct line, so that one retry is enough.
    let line = || {
        let keys: Vec<&str> = required.iter().map(String::as_str).collect();
        format!("Write permissions {{ {} }}", keys.join(", "))
    };
    for key in declared {
        validate(key).map_err(|e| anyhow::anyhow!("{e}. {}", line()))?;
    }
    if let Some(missing) = required.difference(declared).next() {
        anyhow::bail!("undeclared permission '{missing}'. {}", line())
    }
    if strict {
        if let Some(extra) = declared.difference(required).next() {
            anyhow::bail!("unused permission '{extra}'")
        }
    }
    Ok(())
}

pub fn check_host(allow: Option<&str>, required: &Policy) -> Result<()> {
    let Some(list) = allow else { return Ok(()) };
    let mut allowed = Policy::new();
    if list != "none" {
        for name in list.split(',') {
            // Older CLI invocations used unqualified ReadDir methods.
            let key = if name.contains('.') {
                name.to_owned()
            } else {
                format!("repo.{name}")
            };
            validate(&key)?;
            ensure!(allowed.insert(key), "duplicate permission '{name}'");
        }
    }
    if let Some(denied) = required.difference(&allowed).next() {
        anyhow::bail!("denied permission '{denied}'")
    }
    Ok(())
}
