//! Local runs and the isolation broker use the same checked repository operations.
use super::{Data, Grants, Trace};
use crate::{privacy, toolkit};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg_attr(any(windows, test), derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum ReadReply {
    Page(Value),
    Matches(Rc<toolkit::Search>),
}

impl ReadReply {
    pub(super) fn into_data(self, op: &str, args: &[Data]) -> Data {
        match self {
            Self::Matches(hits) => Data::Hits(hits),
            Self::Page(result) => {
                let trace = match op {
                    "log" | "failures" => {
                        Trace::fields([("lines".into(), Trace::path(args[0].text()))].into())
                    }
                    "read" | "lines" | "tail"
                        if result["path"].as_str().is_some_and(privacy::is_source) =>
                    {
                        Trace::Source
                    }
                    _ => Trace::Plain,
                };
                Data::tagged(result, trace)
            }
        }
    }
}

pub(super) fn read_file(
    root: &cap_std::fs::Dir,
    pinned: Option<&std::collections::BTreeMap<String, String>>,
    path: &str,
) -> Result<Value> {
    let view = if let Some(files) = pinned {
        privacy::View {
            text: files
                .get(path)
                .context("read outside approved snapshot")?
                .clone(),
            hidden: vec![],
        }
    } else {
        toolkit::document(root, path).with_context(|| format!("read '{path}'"))?
    };
    let mut doc = json!({"path":path,"redactions":view.hidden.len()});
    doc["text"] = Value::String(view.text);
    Ok(doc)
}

pub(crate) fn repository(
    grants: &Grants,
    op: &str,
    args: &[Data],
    wait_deadline: &mut Option<Instant>,
    preview: bool,
    complete: bool,
) -> Result<ReadReply> {
    let root = grants.root.as_ref().context("missing repository grant")?;
    let result = match op {
        "waitFile" | "waitText" => {
            let condition = if op == "waitFile" {
                toolkit::Wait::File(args[1].int())
            } else {
                toolkit::Wait::Text(args[1].text())
            };
            let until = *wait_deadline
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(grants.wait_ms));
            json!(toolkit::wait(root, args[0].text(), condition, until)?)
        }
        "log" | "failures" => crate::logs::page(
            root,
            op,
            args[0].text(),
            args[1].text(),
            args[2].int(),
            args[3].truth(),
        )?,
        "stat" => toolkit::stat(root, args[0].text())?,
        "exists" => json!(toolkit::exists(root, args[0].text())?),
        "list" => toolkit::list(root, args[0].text())?,
        "projects" => toolkit::projects(root, args[0].text())?,
        "instructions" => toolkit::instructions(root, args[0].text())?,
        "lines" | "tail" => toolkit::excerpt(
            root,
            args[0].text(),
            args[1].int(),
            args.get(2).map(Data::int),
        )?,
        "read" => read_file(root, grants.pinned.as_ref(), args[0].text())?,
        "files" => toolkit::files(
            root,
            args.first().map_or("**/*", Data::text),
            args.get(1).map_or(0, Data::int),
        )?,
        "search" => {
            let hits = toolkit::search(
                root,
                args[0].text(),
                args.get(1).map_or("**/*", Data::text),
                args[2].truth(),
                preview,
                complete,
            )?;
            if grants.answer_only && hits.incomplete() {
                return Err(privacy::Blocked::new("incompleteSearch").into());
            }
            return Ok(ReadReply::Matches(Rc::new(hits)));
        }
        _ => bail!("unsupported repository operation"),
    };
    Ok(ReadReply::Page(result))
}
