//! An opt-in host outcome for an evaluated script. The isolated evaluator
//! produces a value. This code owns the only write and its reservation.
use super::{name, private, request_hash, retrieve_from, Options, Plan, Session};
use crate::{privacy, runtime::Grants, toolkit};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use std::path::Path;

pub(crate) struct Publication {
    output: Dir,
    output_path: String,
    journal: Dir,
    journal_path: String,
    file: String,
    request: String,
    request_hash: String,
}

fn canonical_directory(path: &str) -> Result<String> {
    privacy::path(path)?;
    let path = std::fs::canonicalize(path)?;
    let path = path
        .to_str()
        .context("expected UTF-8 publication directory")?;
    privacy::path(path)?;
    Ok(path.into())
}

fn separate(first: &str, second: &str) -> bool {
    let (first, second) = (Path::new(first), Path::new(second));
    !first.starts_with(second) && !second.starts_with(first)
}

fn check_directory(path: &str, pinned: &Dir, journal: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let _ = journal;
        super::windows::directory_id(Path::new(path), Some(pinned))?;
    }
    #[cfg(not(windows))]
    {
        let current = std::fs::symlink_metadata(path)?;
        let opened = pinned.try_clone()?.into_std_file().metadata()?;
        ensure!(
            current.is_dir()
                && crate::retained::identity(&current, journal)?
                    == crate::retained::identity(&opened, journal)?,
            "publication directory changed"
        );
    }
    Ok(())
}

impl Publication {
    pub fn open(
        root: &str,
        file: &str,
        output: &str,
        journal: &str,
        request: &str,
    ) -> Result<Self> {
        toolkit::output_name(file, true)?;
        privacy::text(request)?;
        let request_hash = request_hash(request)?;
        // Check the journal's requested path before resolving it. A journal
        // supplied through a link must obey the standalone journal rules.
        let journal_handle = private(journal)?;
        let journal_path = canonical_directory(journal)?;
        let output_path = canonical_directory(output)?;
        ensure!(
            separate(root, &output_path)
                && separate(root, &journal_path)
                && separate(&output_path, &journal_path),
            "workspace, publication and journal directories must be separate"
        );
        #[cfg(windows)]
        let output = Dir::from_std_file(super::windows::open_directory(Path::new(&output_path))?);
        #[cfg(not(windows))]
        let output = Dir::open_ambient_dir(&output_path, cap_std::ambient_authority())?;
        check_directory(&output_path, &output, false)?;
        check_directory(&journal_path, &journal_handle, true)?;
        Ok(Self {
            output,
            output_path,
            journal: journal_handle,
            journal_path,
            file: file.into(),
            request: request.into(),
            request_hash,
        })
    }

    pub fn target(&self) -> Value {
        json!({"path":self.file,"requestId":self.request,"mustBeAbsent":true})
    }

    pub fn available(&self) -> Result<()> {
        check_directory(&self.journal_path, &self.journal, true)?;
        check_directory(&self.output_path, &self.output, false)?;
        ensure!(
            !self
                .journal
                .try_exists(name(&self.request_hash, "request"))?,
            "publication already reserved, check jialat_receipt"
        );
        super::preview::check_absent(&self.output, std::iter::once(self.file.as_str()))
    }

    pub fn receipt(&self) -> Result<Value> {
        check_directory(&self.journal_path, &self.journal, true)?;
        retrieve_from(&self.journal, &self.request, true, false)
    }

    pub fn publish(&self, read_plan: &str, value: &Value) -> Result<Value> {
        self.available()?;
        let payload = crate::json::bounded(value, 4096)?;
        privacy::external_value(value)?;
        let grants = Grants {
            output: Some(self.output.try_clone()?),
            ..Grants::default()
        };
        let mut opts = Options::from([
            ("--write-root".into(), self.output_path.clone()),
            ("--journal".into(), self.journal_path.clone()),
            ("--request-id".into(), self.request.clone()),
            ("--max-calls".into(), "1".into()),
            ("--max-processes".into(), "0".into()),
        ]);
        // The parent binds the write to the consuming host's exact policy,
        // approved filename, read plan and complete, screened result.
        opts.insert("readPlan".into(), read_plan.into());
        let required = ["out.writeJson".into()].into();
        let plan = Plan::build(
            "host publication v1",
            &payload,
            &opts,
            &required,
            json!({"out.writeJson":self.target()}),
            &grants,
            4096,
        )?;
        let pinned = plan
            .journal
            .as_ref()
            .context("missing publication journal")?;
        check_directory(&self.journal_path, pinned, true)?;
        let mut session = Session::default();
        let answer = json!({"status":"completed","path":self.file,"requestId":self.request,"planId":plan.id});
        let line = crate::json::bounded(&answer, 4096)?;
        session.reserve(plan, &required)?;
        super::note(&session.audit, "WriteDir", "writeJson");
        if let Err(error) =
            toolkit::write_json(&self.output, &self.file, value, &privacy::Trace::Plain)
        {
            session.failed("publish");
            return Err(error);
        }
        session.complete(&answer, &line)?;
        Ok(answer)
    }
}
