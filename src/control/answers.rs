//! Expiring payloads are separate from permanent request reservations.
//! Only the host can change retention and it is part of the approved plan.
use super::{digest, name, publish, read};
use crate::{privacy, retained};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use std::fs::File;

pub(super) enum Outcome {
    Saved(u64),
    Omitted(&'static str),
}

struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn lock(root: &Dir) -> Result<Lock> {
    #[cfg(windows)]
    let file = super::windows::lock_file(root)?;
    #[cfg(not(windows))]
    let file = root.try_clone()?.into_std_file();
    fs2::FileExt::lock_exclusive(&file)?;
    Ok(Lock(file))
}

fn suffix(expiry: u64) -> String {
    format!("{expiry:016x}.answer")
}

fn parse_name(filename: &str) -> Option<(&str, u64)> {
    let (id, rest) = filename.strip_prefix(".jialat-receipt-")?.split_once('.')?;
    let hex = rest.strip_suffix(".answer")?;
    if id.len() != 64
        || hex.len() != 16
        || !id.bytes().chain(hex.bytes()).all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let expiry = u64::from_str_radix(hex, 16).ok()?;
    (rest == suffix(expiry)).then_some((id, expiry))
}

fn remove(root: &Dir, id: &str, expiry: u64) -> Result<()> {
    let key = suffix(expiry);
    let data = read(root, id, &key)?;
    ensure!(
        data["planId"] == id && data["expiresAt"] == expiry && data.get("answer").is_some(),
        "invalid cached answer"
    );
    root.remove_file(name(id, &key))?;
    Ok(())
}

// The caller holds the journal lock across cleanup, accounting and publication.
fn sweep(root: &Dir, now: u64) -> Result<(u64, u64)> {
    let (mut bytes, mut removed) = (0u64, 0u64);
    for entry in root.entries()? {
        let filename = entry?.file_name();
        let Some(filename) = filename.to_str() else {
            continue;
        };
        let Some((id, expiry)) = parse_name(filename) else {
            continue;
        };
        let meta = root.symlink_metadata(filename)?;
        ensure!(meta.is_file(), "invalid cached answer");
        if expiry <= now {
            remove(root, id, expiry)?;
            removed += 1;
        } else {
            bytes = bytes.saturating_add(meta.len());
        }
    }
    #[cfg(not(windows))]
    if removed > 0 {
        root.try_clone()?.into_std_file().sync_all()?;
    }
    Ok((bytes, removed))
}

pub(super) fn prune(root: &Dir) -> Result<Value> {
    let _lock = lock(root)?;
    let (bytes, removed) = sweep(root, retained::now()?)?;
    Ok(json!({"removed":removed,"answerBytes":bytes}))
}

pub(super) fn save(root: &Dir, id: &str, ttl: u64, value: &Value, line: &str) -> Result<Outcome> {
    // Metadata-only steps do not use the answer store. A blocked cache
    // must not prevent these steps from committing their checkpoints.
    if ttl == 0 {
        return Ok(Outcome::Omitted("disabled"));
    }
    let _lock = lock(root)?;
    let now = retained::now()?;
    let (used, _) = sweep(root, now)?;
    if privacy::external_value(value).is_err() {
        return Ok(Outcome::Omitted("withheld"));
    }
    let expiry = now + ttl;
    let data =
        json!({"planId":id,"expiresAt":expiry,"answer":value,"answerHash":digest(line.as_bytes())});
    if used.saturating_add(serde_json::to_vec(&data)?.len() as u64) > retained::STORE_BYTES {
        return Ok(Outcome::Omitted("quota"));
    }
    publish(root, id, &suffix(expiry), &data)?;
    Ok(Outcome::Saved(expiry))
}

enum Cached {
    Valid(Value),
    Expired,
    Missing,
}

fn fetch(root: &Dir, id: &str, expiry: u64) -> Result<Cached> {
    let _lock = lock(root)?;
    let now = retained::now()?;
    let exists = root.try_exists(name(id, &suffix(expiry)))?;
    if now >= expiry || !exists {
        if exists {
            remove(root, id, expiry)?;
            #[cfg(not(windows))]
            root.try_clone()?.into_std_file().sync_all()?;
        }
        return Ok(if now >= expiry {
            Cached::Expired
        } else {
            Cached::Missing
        });
    }
    ensure!(
        expiry - now <= retained::LIFETIME,
        "invalid answer lifetime"
    );
    let data = read(root, id, &suffix(expiry))?;
    let answer = data.get("answer").context("missing answer")?;
    ensure!(
        data["planId"] == id
            && data["expiresAt"] == expiry
            && data["answerHash"] == digest(&serde_json::to_vec(answer)?),
        "saved answer changed"
    );
    privacy::external_value(answer)?;
    Ok(Cached::Valid(answer.clone()))
}

pub(super) fn lookup(root: &Dir, id: &str, mut receipt: Value, resume: bool) -> Result<Value> {
    if receipt["resumable"] != true {
        ensure!(!resume, "no resumable result");
        return Ok(receipt);
    }
    ensure!(receipt["status"] == "completed", "invalid completion");
    let expiry = receipt["answerExpiresAt"]
        .as_u64()
        .context("invalid answer expiry")?;
    // A damaged cache must not obscure the immutable completion record.
    let reason = match fetch(root, id, expiry) {
        Ok(Cached::Valid(answer)) => return Ok(if resume { answer } else { receipt }),
        Ok(Cached::Expired) => "expired",
        Ok(Cached::Missing) => "missing",
        Err(_) => "invalid",
    };
    ensure!(!resume, "saved answer {reason}, task already completed");
    receipt["resumable"] = json!(false);
    receipt["next"] = json!("done");
    receipt["answerState"] = json!(reason);
    Ok(receipt)
}
