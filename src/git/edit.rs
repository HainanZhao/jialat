// Stage edits as dedicated Git refs. Never open a working file for mutation,
// use the user's index or advance an existing branch. All input objects come from one commit.
use super::Git;
use crate::{privacy, toolkit};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ops::Range};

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

const MAX_EDITS: usize = 20;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub struct Edit {
    pub path: String,
    pub old: String,
    pub replacement: String,
    pub source_replacement: bool,
}

// Find an entry's object id. Git's NUL format preserves quoting, whitespace
// and executable modes, so only this range changes when the tree is rewritten.
fn locate(entries: &str, name: &str, leaf: bool) -> Result<Range<usize>> {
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
    slot.context("path missing from HEAD")
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

// Match every edit against the same original text. Overlapping edits have no
// single meaning, so they are refused.
fn apply(source: &str, edits: &[Edit]) -> Result<(Vec<usize>, String)> {
    let mut found = vec![];
    for edit in edits {
        let at = position(source, &edit.old, &edit.replacement)
            .with_context(|| format!("cannot edit {}", edit.path))?;
        found.push(at);
    }
    let mut order: Vec<_> = found.iter().copied().zip(edits).collect();
    order.sort_by_key(|(at, _)| *at);
    let mut text = String::new();
    let mut end = 0;
    for (at, edit) in order {
        ensure!(at >= end, "edits overlap in {}", edit.path);
        text.push_str(&source[end..at]);
        text.push_str(&edit.replacement);
        end = at + edit.old.len();
    }
    text.push_str(&source[end..]);
    ensure!(text != source, "edits leave the file unchanged");
    Ok((found, text))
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

    /// Plan or publish one change to any number of places in one commit.
    /// Every edit is matched against HEAD, so their order has no effect.
    pub fn edit(
        &self,
        mut edits: Vec<Edit>,
        publish: bool,
        trace: &mut privacy::Trace,
    ) -> Result<Value> {
        ensure!(edits.len() <= MAX_EDITS, "more than {MAX_EDITS} edits");
        let mut size = 0;
        for edit in &edits {
            if !edit.source_replacement {
                privacy::text(&edit.replacement)?;
            }
            ensure!(
                edit.path.len() <= 512 && !edit.path.contains(char::is_control),
                "edit path exceeds limits or contains controls"
            );
            let parts = toolkit::checked_parts(&edit.path)?;
            ensure!(parts.len() <= 24, "edit path exceeds 24 components");
            let length = edit.old.len() + edit.replacement.len();
            ensure!(length <= 2048, "edit text exceeds 2048 bytes");
            size += length;
        }
        ensure!(size <= 8192, "combined edit text exceeds 8192 bytes");
        edits.sort();
        let base = self.object(&["rev-parse", "--verify", "HEAD^{commit}"], None)?;
        let root = std::fs::canonicalize(&self.root)?;
        let scope = root.to_str().context("expected a UTF-8 Git root")?;
        let binding = match edits.as_slice() {
            [e] => serde_json::to_vec(&(
                "jialat-edit-v1",
                scope,
                &base,
                &e.path,
                &e.old,
                &e.replacement,
            ))?,
            _ => {
                let all: Vec<_> = edits
                    .iter()
                    .map(|e| (&e.path, &e.old, &e.replacement))
                    .collect();
                serde_json::to_vec(&("jialat-edits-v1", scope, &base, all))?
            }
        };
        let id = format!("{:x}", Sha256::digest(binding));
        if publish {
            ensure!(
                self.approval.as_deref() == Some(&id),
                "edit differs from approval or HEAD changed"
            );
        }
        // Tree listings by directory. The root is the empty path.
        let mut trees = BTreeMap::<String, String>::new();
        let mut total = 0;
        let mut written = BTreeMap::<String, Vec<u8>>::new();
        let mut places = vec![];
        for group in edits.chunk_by(|a, b| a.path == b.path) {
            let path = &group[0].path;
            let mut object = base.clone();
            let mut dir = String::new();
            let mut names = path.split('/').peekable();
            while let Some(name) = names.next() {
                if !trees.contains_key(&dir) {
                    let entries = self.invoke(&["ls-tree", "-z", &object], None, true)?;
                    total += entries.len();
                    ensure!(total <= 4 * 1024 * 1024, "edit tree exceeds 4 MiB");
                    trees.insert(dir.clone(), entries);
                }
                let slot = locate(&trees[&dir], name, names.peek().is_none())
                    .with_context(|| format!("cannot edit {path}"))?;
                object = trees[&dir][slot].to_owned();
                dir = join(&dir, name);
            }
            let text = self.invoke(&["cat-file", "blob", &object], None, true)?;
            privacy::file(path, &text)?;
            let (found, changed) = apply(&text, group)?;
            ensure!(
                changed.len() <= 4 * 1024 * 1024,
                "edited file exceeds 4 MiB"
            );
            privacy::file(path, &changed)?;
            for (edit, at) in group.iter().zip(found) {
                let prefix = &text[..at];
                let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
                let column = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
                places.push(json!({"path":path,"line":line,"column":column,
                                   "old":edit.old,"replacement":edit.replacement}));
            }
            written.insert(path.clone(), changed.into_bytes());
        }
        let limit = if places.len() == 1 { 4096 } else { 16384 };
        // The first edit keeps its own fields. A reviewer sees the rest in `also`.
        let mut plan = places.remove(0);
        plan["id"] = json!(id);
        plan["base"] = json!(base);
        plan["also"] = json!(places);
        let origin = |entry: &Value| privacy::Trace::path(entry["path"].as_str().unwrap());
        let also = privacy::Trace::items(
            plan["also"]
                .as_array()
                .unwrap()
                .iter()
                .map(origin)
                .collect(),
        );
        *trace = privacy::Trace::fields(
            [
                ("old".into(), origin(&plan)),
                ("replacement".into(), origin(&plan)),
                ("also".into(), also),
            ]
            .into(),
        );
        trace.value(&plan)?;
        crate::json::bounded(&plan, limit)?;
        if !publish {
            return Ok(plan);
        }
        *trace = privacy::Trace::Plain;
        // Objects written before the transaction are unreachable if a later
        // step fails. They can be collected by ordinary Git maintenance.
        let mut objects = BTreeMap::new();
        for (path, bytes) in written {
            let args = ["hash-object", "-w", "--stdin", "--no-filters"];
            objects.insert(path, (self.object(&args, Some(bytes))?, true));
        }
        // Write the deepest directories first, so that a parent sees new ids.
        let mut dirs: Vec<_> = trees.into_iter().collect();
        dirs.sort_by_key(|(dir, _)| std::cmp::Reverse(depth(dir)));
        for (dir, mut entries) in dirs {
            for (path, (object, leaf)) in &objects {
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
                if parent == dir && !path.is_empty() {
                    let slot = locate(&entries, name, *leaf)?;
                    entries.replace_range(slot, object);
                }
            }
            let tree = self.object(&["mktree", "-z"], Some(entries.into_bytes()))?;
            objects.insert(dir, (tree, false));
        }
        let tree = &objects[""].0;
        // Recreating a withdrawn draft within the same second must not
        // make its old receipt valid again.
        let message = format!("JIALAT proposed edit\n\nDraft: {:032x}", toolkit::nonce()?);
        let commit = self.object(&["commit-tree", tree, "-p", &base, "-m", &message], None)?;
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

    // Promote exactly one proposal. A fresh name keeps stale undo receipts
    // from targeting a later promotion of the same content.
    pub fn apply(&self) -> Result<Value> {
        let approved = self
            .apply_receipt
            .as_deref()
            .context("missing apply receipt")?;
        let (id, commit) = receipt(approved)?;
        let parents = self.invoke(&["rev-list", "--parents", "-n", "1", commit], None, true)?;
        let mut parts = parents.split_whitespace();
        ensure!(parts.next() == Some(commit), "proposal commit unavailable");
        let base = oid(parts.next().context("missing proposal parent")?)?;
        ensure!(parts.next().is_none(), "expected one proposal parent");
        let nonce = format!("{:032x}{:032x}", toolkit::nonce()?, toolkit::nonce()?);
        let branch = format!("jialat/{nonce}");
        let answer = json!({"branch":branch,"commit":commit,"receipt":format!("{nonce}:{commit}")});
        privacy::value(&answer)?;
        let tx=format!(
            "verify HEAD {base}\noption no-deref\ndelete refs/jialat/edits/{id} {commit}\noption no-deref\ncreate refs/jialat/applied/{nonce} {commit}\noption no-deref\ncreate refs/heads/{branch} {commit}\n"
        );
        self.invoke(&["update-ref", "--stdin"], Some(tx.into_bytes()), true)
            .context("could not promote proposal, check receipt, HEAD and local refs")?;
        Ok(answer)
    }

    pub fn undo(&self) -> Result<Value> {
        let (nonce, commit) = receipt(
            self.undo_receipt
                .as_deref()
                .context("missing undo receipt")?,
        )?;
        let branch = format!("jialat/{nonce}");
        let answer = json!(branch);
        privacy::value(&answer)?;
        // Other worktrees may have checked out the branch since promotion.
        let worktrees = self.invoke(&["worktree", "list", "--porcelain", "-z"], None, true)?;
        let target = format!("branch refs/heads/{branch}");
        ensure!(
            worktrees.ends_with('\0') && !worktrees.split('\0').any(|s| s == target),
            "cannot undo a checked-out branch"
        );
        let tx=format!(
            "option no-deref\ndelete refs/jialat/applied/{nonce} {commit}\noption no-deref\ndelete refs/heads/{branch} {commit}\n"
        );
        self.invoke(&["update-ref", "--stdin"], Some(tx.into_bytes()), true)
            .context("applied branch changed or undo receipt unavailable")?;
        Ok(answer)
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
        assert!(privacy::file("settings.ini", source)
            .and_then(|_| position(source, old, "caption"))
            .unwrap_err()
            .is::<privacy::Blocked>());
    }
}

#[test]
fn edits_to_one_file_use_original_positions_and_cannot_overlap() {
    let edit = |old: &str, replacement: &str| Edit {
        path: "a".into(),
        old: old.into(),
        replacement: replacement.into(),
        source_replacement: false,
    };
    let (found, text) = apply("one two three", &[edit("three", "one"), edit("one", "1")]).unwrap();
    assert_eq!((found, text.as_str()), (vec![8, 0], "1 two one"));
    assert!(apply("abc", &[edit("ab", "x"), edit("bc", "y")]).is_err());
    assert!(apply("abc", &[edit("ab", "x"), edit("ab", "y")]).is_err());
    assert!(apply("abc", &[edit("a", "ab"), edit("bc", "c")]).is_err());
}
