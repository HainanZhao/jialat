// Read committed bytes by object ID. Git checkout, archive transformations,
// the worktree index and repository filters have no role in this export.
use super::{
    edit::{oid, receipt},
    Git,
};
use crate::{privacy, toolkit};
use anyhow::{ensure, Context, Result};
use std::{collections::HashSet, fs, io::Write, path::Path};

const MIB: usize = 1024 * 1024;
const MAX_BYTES: usize = 32 * MIB;
const MAX_FILES: usize = 4096;

struct Entry<'a> {
    name: &'a str,
    id: &'a str,
    size: usize,
    executable: bool,
}

fn manifest(list: &str) -> Result<Vec<Entry<'_>>> {
    ensure!(list.ends_with('\0'), "empty or incomplete proposal tree");
    let mut size = 0usize;
    let mut files = Vec::new();
    for row in list.split_terminator('\0') {
        ensure!(files.len() < MAX_FILES, "too many proposal files");
        let (meta, name) = row.split_once('\t').context("invalid proposal entry")?;
        ensure!(
            name.len() <= 1024 && !name.contains(char::is_control),
            "unsupported proposal path"
        );
        ensure!(
            toolkit::checked_parts(name)?.len() <= 64,
            "proposal path too deep"
        );
        let mut fields = meta.split_ascii_whitespace();
        let mode = fields.next().context("missing file mode")?;
        ensure!(
            matches!(mode, "100644" | "100755") && fields.next() == Some("blob"),
            "proposal must contain only regular files"
        );
        let id = oid(fields.next().context("missing file id")?)?;
        let bytes: usize = fields.next().context("missing file size")?.parse()?;
        ensure!(
            fields.next().is_none() && bytes <= 4 * MIB,
            "invalid or oversized proposal file"
        );
        size += bytes;
        ensure!(size <= MAX_BYTES, "proposal exceeds 32 MiB");
        files.push(Entry {
            name,
            id,
            size: bytes,
            executable: mode == "100755",
        });
    }
    Ok(files)
}

impl Git {
    pub fn proposal_commit(&self, value: &str) -> Result<String> {
        let (id, expected) = receipt(value)?;
        let reference = format!("refs/jialat/edits/{id}");
        let actual = self
            .invoke(&["show-ref", "--verify", "--hash", &reference], None, true)
            .context("proposal unavailable")?;
        ensure!(actual.trim_end() == expected, "stale proposal receipt");
        Ok(expected.to_owned())
    }

    pub fn export(&self, commit: &str, root: &Path) -> Result<()> {
        let tree = self.invoke(&["ls-tree", "-rlz", "--full-tree", commit], None, true)?;
        let files = manifest(&tree)?;
        let mut requests = Vec::new();
        for file in &files {
            writeln!(requests, "{}", file.id)?;
        }
        let batch = self.bytes(
            &["cat-file", "--batch"],
            Some(requests),
            true,
            MAX_BYTES + MAX_FILES * 96,
        )?;
        let mut directories = HashSet::new();
        let mut remaining = batch.as_slice();
        for file in files {
            let header = format!("{} blob {}\n", file.id, file.size);
            let data = remaining
                .strip_prefix(header.as_bytes())
                .context("unexpected proposal blob")?;
            let (body, rest) = data
                .split_at_checked(file.size)
                .context("truncated proposal blob")?;
            remaining = rest
                .strip_prefix(b"\n")
                .context("missing blob terminator")?;
            privacy::text(&String::from_utf8_lossy(body))?;
            // A case-insensitive or normalizing filesystem may collapse
            // distinct Git directories. Never silently merge them.
            for (index, _) in file.name.match_indices('/') {
                let parent = &file.name[..index];
                if directories.insert(parent) {
                    fs::create_dir(root.join(parent))?;
                }
            }
            let path = root.join(file.name);
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(if file.executable { 0o700 } else { 0o600 });
            }
            #[cfg(not(unix))]
            let _ = file.executable;
            options.open(path)?.write_all(body)?;
        }
        ensure!(remaining.is_empty(), "unexpected trailing proposal output");
        Ok(())
    }
}

#[test]
fn manifest_checks_names_modes_and_bounds_before_fetching_blobs() {
    let id = "1".repeat(40);
    let row = |name: &str, size: usize| format!("100644 blob {id} {size}\t{name}\0");
    assert_eq!(manifest(&row("dir/π file", 0)).unwrap().len(), 1);
    for path in ["../outside", ".git/config", ".env", "d//x", "a\nb", "/root"] {
        assert!(manifest(&row(path, 4)).is_err());
    }
    assert!(manifest(&row("huge", 4 * MIB + 1)).is_err());
    assert!(manifest(&row("many", 4 * MIB).repeat(9)).is_err());
    assert!(manifest(&row("tiny", 0).repeat(MAX_FILES + 1)).is_err());
    assert!(manifest(&format!("160000 commit {id} -\tlib\0")).is_err());
}
