mod edit;
pub(crate) use edit::receipt;
pub use edit::Edit;
mod snapshot;
use crate::{process, toolkit};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
pub use snapshot::Inputs;
use std::path::Path;

#[derive(Default)]
pub struct Git {
    pub client: String,
    pub root: String,
    pub approval: Option<String>,
    pub withdrawal: Option<String>,
    pub apply_receipt: Option<String>,
    pub undo_receipt: Option<String>,
}
impl Git {
    fn run(&self, args: &[&str]) -> Result<String> {
        self.invoke(args, None, false)
    }
    fn invoke(&self, args: &[&str], input: Option<Vec<u8>>, edit: bool) -> Result<String> {
        String::from_utf8(self.bytes(args, input, edit, 4 * 1024 * 1024)?)
            .context("expected UTF-8 Git output")
    }
    fn bytes(
        &self,
        args: &[&str],
        input: Option<Vec<u8>>,
        edit: bool,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let mut cmd = process::command(&self.client);
        cmd.current_dir(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .args([
                "--no-pager",
                "--no-optional-locks",
                "--literal-pathspecs",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "color.ui=false",
            ]);
        if edit {
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "JIALAT")
                .env("GIT_COMMITTER_NAME", "JIALAT")
                .env("GIT_AUTHOR_EMAIL", "draft@jialat.invalid")
                .env("GIT_COMMITTER_EMAIL", "draft@jialat.invalid")
                .args([
                    "--no-replace-objects",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgSign=false",
                    "-c",
                    "gc.auto=0",
                ]);
        }
        cmd.args(args);
        let output = process::capture_input(cmd, input, 15000, limit)?;
        ensure!(!output.timeout, "Git timed out");
        ensure!(output.complete, "Git output exceeds {limit} bytes");
        ensure!(
            output.code == 0,
            "Git failed with exit code {}",
            output.code
        );
        Ok(output.stdout)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            Path::new(&self.root).join(".git").exists()
                && self.run(&["rev-parse", "--show-prefix"])?.trim().is_empty(),
            "expected the Git worktree root"
        );
        Ok(())
    }
    pub fn status(&self) -> Result<Value> {
        parse(&self.run(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ])?)
    }
    pub fn branch(&self) -> Result<Value> {
        let name = self.run(&["branch", "--show-current"])?;
        Ok(json!(name.trim_end()))
    }
    pub fn log(&self, n: i64) -> Result<Value> {
        ensure!((1..=100).contains(&n), "expected 1 to 100 commits");
        let raw = self.run(&[
            "log",
            "--no-show-signature",
            "-z",
            "--format=%H%x00%s",
            "-n",
            &n.to_string(),
        ])?;
        let mut fields = raw.split_terminator('\0');
        let mut rows = vec![];
        while let Some(id) = fields.next() {
            rows.push(json!({"id":id,"subject":fields.next().context("invalid git log")?}));
        }
        Ok(Value::Array(rows))
    }
    pub fn changed(&self, pattern: &str, untracked: bool) -> Result<Value> {
        let matcher = toolkit::glob(pattern)?;
        let mut paths = vec![];
        // Distinguish an unborn branch from a failed Git command.
        let state = self.run(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=no",
            "--ignore-submodules=all",
        ])?;
        let head = state
            .lines()
            .find_map(|s| s.strip_prefix("# branch.oid "))
            .context("missing Git branch status")?
            != "(initial)";
        if head {
            paths.extend(
                self.run(&[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--ignore-submodules=all",
                    "--name-only",
                    "-z",
                    "--diff-filter=ACMRTUXB",
                    "HEAD",
                    "--",
                ])?
                .split_terminator('\0')
                .map(str::to_owned),
            );
        } else {
            let status = self.status()?;
            for row in status.as_array().unwrap() {
                if row["untracked"] == false && row["worktree"] != "D" && row["index"] != "D" {
                    paths.push(row["path"].as_str().unwrap().to_owned());
                }
            }
        }
        if untracked {
            paths.extend(
                self.run(&["ls-files", "--others", "--exclude-standard", "-z", "--"])?
                    .split_terminator('\0')
                    .map(str::to_owned),
            );
        }
        paths.retain(|p| matcher.is_match(p) && crate::privacy::path(p).is_ok());
        paths.sort();
        paths.dedup();
        Ok(json!(paths))
    }
    pub fn diff(
        &self,
        path: &str,
        staged: bool,
        trace: &mut crate::privacy::Trace,
    ) -> Result<Value> {
        ensure!(
            path == "."
                || (!path.contains(['\\', ':', '\0'])
                    && !path.split('/').any(|s| matches!(s, "" | "." | ".."))),
            "invalid relative Git path"
        );
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
        ];
        if staged {
            args.push("--cached");
        }
        let mut names = args.clone();
        names.extend(["--name-status", "-z", "--", path]);
        let raw = self.run(&names)?;
        let mut fields = raw.split_terminator('\0');
        let mut paths = Vec::new();
        let mut source_only = !raw.is_empty();
        while let Some(status) = fields.next() {
            if status.starts_with(['R', 'C']) {
                let old = fields.next().context("missing Git origin path")?;
                crate::privacy::path(old)?;
                source_only &= crate::privacy::is_source(old);
            }
            let name = fields.next().context("missing Git path")?;
            crate::privacy::path(name)?;
            source_only &= crate::privacy::is_source(name);
            paths.push(name);
        }
        // Hunk context alone may omit a private key header. Request enough
        // context to cover the entire bounded capture. Refuse larger diffs.
        args.push("--full-index");
        let mut full = args.clone();
        full.extend(["--unified=4194304", "--", path]);
        let context = self.run(&full)?;
        // A mixed or renamed patch takes the stricter policy.
        if source_only {
            crate::privacy::file(paths[0], &context)?;
        } else {
            crate::privacy::external(&context)?;
        }
        args.extend(["--", path]);
        let patch = self.run(&args)?;
        // Headers and full before/after object IDs must describe the same
        // content, even when diffing a mutable checkout or index.
        fn identities(diff: &str) -> impl Iterator<Item = &str> {
            diff.lines()
                .filter(|s| s.starts_with("diff --git ") || s.starts_with("index "))
        }
        ensure!(
            identities(&context).eq(identities(&patch)),
            "Git diff changed while screening"
        );
        if source_only {
            crate::privacy::file(paths[0], &patch)?;
            *trace = crate::privacy::Trace::fields(
                [("text".into(), crate::privacy::Trace::Source)].into(),
            );
        }
        Ok(json!({"paths":paths,"text":patch}))
    }
}
fn parse(raw: &str) -> Result<Value> {
    let mut fields = raw.split_terminator('\0');
    let mut rows = vec![];
    while let Some(row) = fields.next() {
        let status = row.get(..2).context("invalid Git status")?;
        ensure!(
            status.is_ascii() && row.as_bytes().get(2) == Some(&b' '),
            "invalid Git status"
        );
        let original = if status.contains(['R', 'C']) {
            fields.next().context("missing rename source")?
        } else {
            ""
        };
        if crate::privacy::path(&row[3..]).is_err() || crate::privacy::path(original).is_err() {
            continue;
        }
        rows.push(
            json!({"path":&row[3..],"original":original,"index":status[..1].trim(),
            "worktree":status[1..].trim(),"untracked":status=="??"}),
        );
    }
    Ok(Value::Array(rows))
}
