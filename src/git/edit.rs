// Stage edits as dedicated Git refs. Never open a working file for mutation,
// use the user's index or move a branch. All input objects come from one commit.
use super::Git;
use crate::{privacy, toolkit};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ops::Range;

fn hex(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(super) fn oid(raw: &str) -> Result<&str> {
    ensure!(
        matches!(raw.len(), 40 | 64) && hex(raw) && raw.bytes().any(|b| b != b'0'),
        "invalid Git object id"
    );
    Ok(raw)
}

struct Tree {
    // Git's NUL format preserves quoting, whitespace and executable modes.
    entries: String,
    slot: Range<usize>,
}

impl Tree {
    fn locate(entries: String, name: &str, leaf: bool) -> Result<Self> {
        let mut start = 0;
        let mut slot = None;
        ensure!(entries.ends_with('\0'), "missing Git tree entries");
        for row in entries.split_terminator('\0') {
            let (header, path) = row.split_once('\t').context("invalid Git tree entry")?;
            if path == name {
                ensure!(slot.is_none(), "ambiguous Git tree entry");
                let (kind, id) = header.rsplit_once(' ').context("invalid Git object")?;
                ensure!(
                    if leaf {
                        matches!(kind, "100644 blob" | "100755 blob")
                    } else {
                        kind == "040000 tree"
                    },
                    "expected ordinary tracked file without links"
                );
                let end = start + header.len();
                slot = Some(end - oid(id)?.len()..end);
            }
            start += row.len() + 1;
        }
        Ok(Self {
            entries,
            slot: slot.context("path missing from HEAD")?,
        })
    }
}

fn position(source: &str, old: &str, replacement: &str) -> Result<usize> {
    ensure!(
        !old.is_empty() && old != replacement,
        "expected a nonempty match and an actual edit"
    );
    ensure!(
        !source.contains('\0') && !replacement.contains('\0'),
        "binary edits unsupported"
    );
    privacy::text(source)?;
    let at = source.find(old).context("edit text not found")?;
    // str::matches skips overlaps such as "aa" in "aaa".
    let next = at + old.chars().next().unwrap().len_utf8();
    ensure!(!source[next..].contains(old), "edit text is ambiguous");
    Ok(at)
}

pub(super) fn receipt(value: &str) -> Result<(&str, &str)> {
    let (id, commit) = value.split_once(':').context("expected proposal receipt")?;
    ensure!(id.len() == 64 && hex(id), "invalid proposal id");
    privacy::text(id)?;
    Ok((id, oid(commit)?))
}

impl Git {
    fn object(&self, args: &[&str], data: Option<Vec<u8>>) -> Result<String> {
        let output = self.invoke(args, data, true)?;
        Ok(oid(output.trim_end())?.to_owned())
    }

    pub fn edit(&self, path: &str, old: &str, replacement: &str, publish: bool) -> Result<Value> {
        ensure!(
            path.len() <= 512 && !path.contains(char::is_control),
            "edit path exceeds limits or contains controls"
        );
        let parts = toolkit::checked_parts(path)?;
        ensure!(parts.len() <= 24, "edit path exceeds 24 components");
        ensure!(
            old.len() + replacement.len() <= 2048,
            "edit text exceeds 2048 bytes"
        );
        let base = self.object(&["rev-parse", "--verify", "HEAD^{commit}"], None)?;
        let root = std::fs::canonicalize(&self.root)?;
        let scope = root.to_str().context("expected a UTF-8 Git root")?;
        let binding =
            serde_json::to_vec(&("jialat-edit-v1", scope, &base, path, old, replacement))?;
        let id = format!("{:x}", Sha256::digest(binding));
        if publish {
            ensure!(
                self.approval.as_deref() == Some(&id),
                "edit differs from approval or HEAD changed"
            );
        }
        let mut trees = vec![];
        let mut object = base.clone();
        let mut total = 0;
        for (index, part) in parts.iter().enumerate() {
            let entries = self.invoke(&["ls-tree", "-z", &object], None, true)?;
            total += entries.len();
            ensure!(total <= 4 * 1024 * 1024, "edit tree exceeds 4 MiB");
            let tree = Tree::locate(entries, part, index + 1 == parts.len())?;
            object = tree.entries[tree.slot.clone()].to_owned();
            trees.push(tree);
        }
        let mut text = self.invoke(&["cat-file", "blob", &object], None, true)?;
        privacy::file(path, &text)?;
        let at = position(&text, old, replacement)?;
        let prefix = &text[..at];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        let column = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
        let plan = json!({"id":id,"base":base,"path":path,"line":line,"column":column,
                          "old":old,"replacement":replacement});
        privacy::value(&plan)?;
        crate::json::bounded(&plan, 4096)?;
        text.replace_range(at..at + old.len(), replacement);
        ensure!(text.len() <= 4 * 1024 * 1024, "edited file exceeds 4 MiB");
        privacy::file(path, &text)?;
        if !publish {
            return Ok(plan);
        }
        // Objects written before the transaction are unreachable if a later
        // step fails. They can be collected by ordinary Git maintenance.
        object = self.object(
            &["hash-object", "-w", "--stdin", "--no-filters"],
            Some(text.into_bytes()),
        )?;
        for mut tree in trees.into_iter().rev() {
            tree.entries.replace_range(tree.slot, &object);
            object = self.object(&["mktree", "-z"], Some(tree.entries.into_bytes()))?;
        }
        // Recreating a withdrawn draft within the same second must not
        // make its old receipt valid again.
        let message = format!("JIALAT proposed edit\n\nDraft: {:032x}", toolkit::nonce()?);
        let commit = self.object(&["commit-tree", &object, "-p", &base, "-m", &message], None)?;
        let proposal = json!({"commit":commit,"receipt":format!("{id}:{commit}")});
        privacy::value(&proposal)?;
        // Check HEAD and acquire the draft name in one ref transaction.
        let tx = format!(
            "verify HEAD {base}\noption no-deref\ncreate refs/jialat/edits/{id} {commit}\n"
        );
        self.invoke(&["update-ref", "--stdin"], Some(tx.into_bytes()), true)
            .context("could not publish proposal, check HEAD and existing proposals")?;
        Ok(proposal)
    }

    pub fn withdraw(&self) -> Result<Value> {
        let (id, commit) = receipt(
            self.withdrawal
                .as_deref()
                .context("missing withdrawal receipt")?,
        )?;
        let reference = format!("refs/jialat/edits/{id}");
        // A conditional deletion is limited to this one namespaced ref.
        self.invoke(
            &["update-ref", "--no-deref", "-d", &reference, commit],
            None,
            true,
        )
        .context("proposal changed or unavailable")?;
        Ok(json!(id))
    }
}

#[test]
fn exact_replacement_counts_overlapping_unicode_matches() {
    assert!(position("πππ", "ππ", "z").is_err());
    assert!(position("abc", "", "z").is_err());
    assert!(position("abc", "d", "z").is_err());
    assert!(position("abc", "a", "a").is_err());
    assert_eq!(position("πabc", "ab", "z").unwrap(), 2);
}

#[test]
fn never_remove_the_label_that_protects_a_hidden_literal() {
    let source = "let password = \"Planted_Canary_73\";\nlet visible = 1;";
    for old in ["password", "visible", "Planted_Canary_73", "absent"] {
        assert!(position(source, old, "caption")
            .unwrap_err()
            .is::<privacy::Blocked>());
    }
}
