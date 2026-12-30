//! Explicit host-scoped result storage. No store is opened for tool.run().
#[cfg(windows)]
use crate::control::windows;
use crate::{privacy, process::Tool, toolkit};
use anyhow::{ensure, Context, Result};
use cap_std::fs::Dir;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const LIFETIME: u64 = 8 * 3600;
const SESSION_BYTES: u64 = 16 << 20;
pub(crate) const STORE_BYTES: u64 = 64 << 20;
const RECORD_BYTES: u64 = 2 << 20; // both 128 KiB streams with JSON escaping
const PREFIX: &str = ".jialat-result-";

pub struct Store {
    dir: Dir,
    path: PathBuf,
    session: String,
    binding: String,
    reference: Option<String>,
    launched: Cell<bool>,
}

pub(crate) fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[cfg(unix)]
pub(crate) fn identity(meta: &std::fs::Metadata, private: bool) -> Result<(u64, u64, u32)> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no arguments or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    if private {
        ensure!(
            meta.uid() == uid && meta.mode() & 0o077 == 0 && (meta.is_dir() || meta.nlink() == 1),
            "result store must be private and owned by the current user"
        );
    }
    Ok((meta.dev(), meta.ino(), uid))
}
#[cfg(not(any(unix, windows)))]
pub(crate) fn identity(_: &std::fs::Metadata, _: bool) -> Result<(u64, u64, u32)> {
    anyhow::bail!("private output storage requires Unix ownership checks")
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// One immutable record covers both streams, so privacy can be rechecked
// across the stream boundary. Bind the host-approved digest to one stream.
fn reference(id: &str, stream: &str, bytes: &[u8]) -> String {
    let digest = Sha256::new()
        .chain_update(id)
        .chain_update(stream)
        .chain_update(bytes)
        .finalize();
    format!("{id}:{stream}:{digest:x}")
}

impl Store {
    pub fn open(
        root: &str,
        workspace: &str,
        session: &str,
        scope: &str,
        reference: Option<&str>,
    ) -> Result<Self> {
        ensure!(
            !session.is_empty() && !scope.is_empty(),
            "empty result session or scope"
        );
        privacy::path(root)?;
        let meta = std::fs::symlink_metadata(root)?;
        ensure!(
            meta.is_dir(),
            "expected a private result directory without links"
        );
        let path = std::fs::canonicalize(root)?;
        privacy::path(path.to_str().context("expected UTF-8 store path")?)?;
        let workspace = std::fs::canonicalize(workspace)?;
        let workspace_meta = workspace.metadata()?;
        ensure!(workspace_meta.is_dir(), "expected workspace directory");
        #[cfg(not(windows))]
        let (dir, root_id, workspace_id) = {
            let root_id = identity(&meta, true)?;
            let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority())?;
            ensure!(
                identity(&dir.try_clone()?.into_std_file().metadata()?, true)? == root_id,
                "result store changed"
            );
            (dir, root_id, identity(&workspace_meta, false)?)
        };
        #[cfg(windows)]
        let (dir, root_id, workspace_id) = {
            let dir = windows::private(root)?;
            let root_id = windows::directory_id(&path, Some(&dir))?;
            (dir, root_id, windows::directory_id(&workspace, None)?)
        };
        let session = format!("{:x}", Sha256::digest(session));
        let binding = serde_json::to_vec(&(
            "v1",
            root_id,
            workspace_id,
            &workspace,
            &session,
            scope,
            privacy::strict(),
        ))?;
        let store = Self {
            dir,
            path,
            session,
            binding: format!("{:x}", Sha256::digest(binding)),
            reference: reference.map(str::to_owned),
            launched: Cell::new(false),
        };
        store.separate(&workspace)?;
        Ok(store)
    }
    pub fn separate(&self, other: impl AsRef<Path>) -> Result<()> {
        let other = other.as_ref().canonicalize()?;
        ensure!(
            !self.path.starts_with(&other) && !other.starts_with(&self.path),
            "result store must be separate from workspace and data roots"
        );
        Ok(())
    }
    #[cfg(windows)]
    fn lock(&self) -> Result<std::fs::File> {
        windows::directory_id(&self.path, Some(&self.dir))?;
        windows::verify(&self.dir.try_clone()?.into_std_file(), true)?;
        let file = windows::lock_file(&self.dir)?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(file)
    }
    #[cfg(not(windows))]
    fn lock(&self) -> Result<std::fs::File> {
        // A capability directory can be O_PATH on Linux, which supports
        // metadata but not flock. Open a readable handle and verify that
        // the host path still identifies the granted directory.
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        }
        let lock = options.open(&self.path)?;
        ensure!(
            identity(&lock.metadata()?, true)?
                == identity(&self.dir.try_clone()?.into_std_file().metadata()?, true)?,
            "result store changed"
        );
        fs2::FileExt::lock_exclusive(&lock)?;
        Ok(lock)
    }
    // The caller holds the directory lock across accounting and publication.
    fn prune(&self, time: u64) -> Result<(u64, u64)> {
        let (mut total, mut own) = (0u64, 0u64);
        for entry in self.dir.entries()? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(rest) = name.strip_prefix(PREFIX) else {
                continue;
            };
            let Some((session, id)) = rest.split_once('-') else {
                continue;
            };
            if !hex(session, 64) || !hex(id, 48) {
                continue;
            }
            let meta = self.dir.symlink_metadata(name)?;
            ensure!(meta.is_file(), "invalid result entry");
            if u64::from_str_radix(&id[..16], 16)? <= time {
                self.dir.remove_file(name)?;
                continue;
            }
            total = total.saturating_add(meta.len());
            if session == self.session {
                own = own.saturating_add(meta.len());
            }
        }
        Ok((own, total))
    }
    fn save(&self, stdout: &str, stderr: &str) -> Result<(String, String)> {
        let _lock = self.lock()?;
        let time = now()?;
        let (own, total) = self.prune(time)?;
        let id = format!("{:016x}{:032x}", time + LIFETIME, toolkit::nonce()?);
        let bytes = serde_json::to_vec(&(&self.binding, &id, stdout, stderr))?;
        let n = bytes.len() as u64;
        ensure!(
            n <= RECORD_BYTES && own <= SESSION_BYTES - n && total <= STORE_BYTES - n,
            "result quota exceeded"
        );
        let refs = (
            reference(&id, "stdout", &bytes),
            reference(&id, "stderr", &bytes),
        );
        privacy::text(&refs.0)?;
        privacy::text(&refs.1)?;
        let name = format!("{PREFIX}{}-{id}", self.session);
        #[cfg(windows)]
        windows::publish(&self.dir, &name, &bytes)?;
        #[cfg(not(windows))]
        toolkit::write_bytes(&self.dir, &name, &bytes)?;
        Ok(refs)
    }
    fn load(&self) -> Result<(String, String)> {
        let reference_text = self.reference.as_deref().context("missing result")?;
        let mut pieces = reference_text.split(':');
        let id = pieces.next().unwrap_or_default();
        let stream = pieces.next().unwrap_or_default();
        ensure!(
            hex(id, 48) && matches!(stream, "stdout" | "stderr"),
            "bad reference"
        );
        let _lock = self.lock()?;
        let time = now()?;
        self.prune(time)?;
        let expiry = u64::from_str_radix(&id[..16], 16)?;
        ensure!(expiry > time && expiry <= time + LIFETIME, "expired");
        let name = format!("{PREFIX}{}-{id}", self.session);
        ensure!(self.dir.symlink_metadata(&name)?.is_file(), "not a file");
        let file = self.dir.open(name)?.into_std();
        let meta = file.metadata()?;
        #[cfg(not(windows))]
        identity(&meta, true)?;
        #[cfg(windows)]
        windows::verify(&file, false)?;
        ensure!(
            meta.is_file() && meta.len() <= RECORD_BYTES,
            "invalid record"
        );
        let mut bytes = Vec::new();
        file.take(RECORD_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == meta.len() && reference(id, stream, &bytes) == reference_text,
            "result changed"
        );
        let (binding, saved_id, stdout, stderr): (String, String, String, String) =
            serde_json::from_slice(&bytes)?;
        ensure!(
            binding == self.binding && saved_id == id,
            "result scope changed"
        );
        privacy::capture(&stdout, &stderr)?;
        Ok((
            stream.to_owned(),
            if stream == "stdout" { stdout } else { stderr },
        ))
    }

    pub fn read(&self, first: i64, count: i64) -> Result<Value> {
        ensure!(
            first > 0 && (1..=1000).contains(&count),
            "expected first >= 1 and count in 1..1000"
        );
        let (stream, body) = self
            .load()
            .map_err(|_| anyhow::anyhow!("result unavailable"))?;
        let mut lines = body
            .split_inclusive('\n')
            .skip(usize::try_from(first - 1)?)
            .peekable();
        ensure!(
            first == 1 || lines.peek().is_some(),
            "first line out of range"
        );
        let mut text = String::new();
        let mut bytes = 2; // JSON quotes around the page.
        let mut next = first;
        while next - first < count {
            let Some(line) = lines.peek() else { break };
            let encoded = crate::json::bounded(line, 3500);
            if encoded
                .as_ref()
                .map_or(true, |s| bytes + s.len() - 2 > 3500)
            {
                ensure!(!text.is_empty(), "single retained line exceeds page budget");
                break;
            }
            bytes += encoded?.len() - 2;
            text.push_str(line);
            lines.next();
            next += 1;
        }
        let more = lines.peek().is_some();
        Ok(
            json!({"stream":stream,"first":first,"text":text,"more":more,"next":more.then_some(next)}),
        )
    }
    pub fn capture(&self, tool: &Tool) -> Result<Value> {
        ensure!(!self.launched.replace(true), "capture already attempted");
        let out = tool.execute()?;
        let mut result = json!({"exitCode":out.code,"timedOut":out.timeout,"complete":out.complete,
            "retention":"incomplete","stdoutRef":null,"stderrRef":null,"stdoutTail":null,"stderrTail":null,
            "stdoutOmittedBytes":out.totals.map(|n|n.0),"stderrOmittedBytes":out.totals.map(|n|n.1)});
        if !out.complete {
            return Ok(result);
        }
        result["retention"] = json!("withheld");
        let (Ok(stdout), Ok(stderr)) = (
            std::str::from_utf8(&out.stdout),
            std::str::from_utf8(&out.stderr),
        ) else {
            return Ok(result);
        };
        if privacy::capture(stdout, stderr).is_err() {
            return Ok(result);
        }
        for (stream, body) in [("stdout", stdout), ("stderr", stderr)] {
            let tail = if body.len() <= 800 {
                body
            } else {
                body[body.ceil_char_boundary(body.len() - 800)..]
                    .split_once('\n')
                    .map_or("", |(_, tail)| tail)
            };
            if crate::json::fits(&tail, 1200) && privacy::external(tail).is_ok() {
                result[format!("{stream}Tail")] = json!(tail);
                result[format!("{stream}OmittedBytes")] = json!(body.len() - tail.len());
            }
        }
        match self.save(stdout, stderr) {
            Ok((out_ref, err_ref)) => {
                result["retention"] = json!("saved");
                result["stdoutRef"] = json!(out_ref);
                result["stderrRef"] = json!(err_ref);
            }
            Err(_) => result["retention"] = json!("unavailable"),
        }
        Ok(result)
    }
}
