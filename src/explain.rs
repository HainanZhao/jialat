// A plain-language summary for the person who approves a script. It is built
// from the checked permissions only. Text written by the script never appears,
// so a comment or a string cannot describe the script as something it is not.
use crate::permissions::Policy;
use anyhow::{Context, Result};
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Read,
    Change,
    Run,
    Contact,
}
use Kind::*;

const KINDS: [(Kind, &str, &str); 4] = [
    (Read, "READ", ""),
    (Change, "CHANGE", "change or create files"),
    (Run, "RUN", "run your programs or tests"),
    (Contact, "CONTACT", "contact another system"),
];

fn describe(permission: &str) -> Option<(Kind, &'static str)> {
    Some(match permission {
        "repo.read" | "repo.lines" | "repo.tail" => (Read, "the contents of files in the workspace"),
        "repo.log" | "repo.failures" => (Read, "log files in the workspace"),
        "repo.search" => (Read, "matching lines from files in the workspace"),
        "repo.files" | "repo.list" => (Read, "file names and sizes in the workspace"),
        "repo.stat" | "repo.exists" => (Read, "whether a file exists, and its size"),
        "repo.waitFile" => (Read, "whether a file has appeared, by waiting for it"),
        "repo.waitText" => (Read, "whether a file contains a text, by waiting for it"),
        "repo.instructions" => (Read, "agent instruction files in the workspace"),
        "repo.projects" => (Read, "project manifests in the workspace"),
        "out.writeJson" => (Change, "create new JSON files in the output folder"),
        "out.create" => (Change, "create new text files in the output folder"),
        "out.copy" => (Change, "copy workspace files into the output folder"),
        "git.status" | "git.changed" => (Read, "which files changed in Git"),
        "git.branch" => (Read, "the current Git branch name"),
        "git.log" => (Read, "Git commit subjects"),
        "git.diff" => (Read, "the contents of Git changes"),
        "git.plan" => (Read, "committed files, to preview an edit without making it"),
        "git.propose" => (
            Change,
            "save the one edit you approve as a separate Git commit, leaving your files and branch alone",
        ),
        "git.withdraw" => (Change, "remove the one proposed edit you name"),
        "git.apply" => (Change, "promote the approved proposal to a new local branch without checking it out"),
        "git.undo" => (Change, "remove the approved JIALAT branch if unchanged and not checked out"),
        "tool.run" => (Run, "the one program you configure. It can do anything you can"),
        "tool.capture" => (Run, "the configured program and save screened output in the private result store"),
        "output.read" => (Read, "the saved output stream you authorize, without running the program"),
        "project.test" => (Run, "your test program. It can do anything you can"),
        "project.verify" => (Run, "your test program on a proposed edit. It can do anything you can"),
        "os.info" | "os.disk" | "os.memory" | "os.uptime" | "os.cpuTemperature" => {
            (Read, "basic facts about this computer")
        }
        "cron.plan" => (Read, "a schedule, to preview it without installing it"),
        "cron.install" => (Change, "install the one scheduled job you approve"),
        "remote.info" | "remote.disk" | "remote.memory" | "remote.uptime"
        | "remote.cpuTemperature" => (Contact, "the SSH host you configure, for basic system facts"),
        _ => return None,
    })
}

pub fn effect(permission: &str) -> &'static str {
    match describe(permission).map(|(kind, _)| kind) {
        Some(Read) => "read",
        Some(Change) => "change",
        Some(Run) => "run",
        Some(Contact) | None => "contact",
    }
}

/// `service` is the handle of the loaded module, if there is one.
pub fn text(
    required: &Policy,
    unused: usize,
    service: Option<&str>,
    fingerprint: &str,
) -> Result<String> {
    let mut lines: Vec<(Kind, String, Vec<&str>)> = vec![];
    for permission in required {
        let (kind, meaning) = match permission.split_once('.') {
            Some((handle, method)) if Some(handle) == service => (
                Contact,
                format!(
                    "the service '{handle}' and call '{method}', which may change things there"
                ),
            ),
            _ => {
                let (kind, meaning) = describe(permission)
                    .with_context(|| format!("no description for permission '{permission}'"))?;
                (kind, meaning.to_owned())
            }
        };
        match lines.iter_mut().find(|(_, m, _)| *m == meaning) {
            Some((.., names)) => names.push(permission),
            None => lines.push((kind, meaning, vec![permission])),
        }
    }
    let mut out = String::new();
    if lines.is_empty() {
        out.push_str("This script only calculates. It uses no files, programs or services.\n");
    } else {
        out.push_str("If you allow it, this script can\n");
        for (kind, label, _) in KINDS {
            for (_, meaning, names) in lines.iter().filter(|(k, ..)| *k == kind) {
                writeln!(out, "  {label:<8} {meaning} ({})", names.join(", "))?;
            }
        }
        let absent: Vec<_> = KINDS
            .iter()
            // An edit also reads the file it changes, so never deny reading.
            .filter(|(kind, ..)| *kind != Read && !lines.iter().any(|(k, ..)| k == kind))
            .map(|(.., meaning)| *meaning)
            .collect();
        // A child program is outside JIALAT's control, so promise nothing.
        if lines.iter().any(|(kind, ..)| *kind == Run) {
            out.push_str("\nJIALAT cannot limit what the program does once it starts.\n");
        } else if let [others @ .., last] = absent.as_slice() {
            let list = if others.is_empty() {
                last.to_string()
            } else {
                format!("{} or {last}", others.join(", "))
            };
            writeln!(out, "\nIt cannot {list}.")?;
        }
    }
    if unused > 0 {
        writeln!(
            out,
            "\nIt also lists {unused} permission(s) that it never uses."
        )?;
    }
    let allow = if required.is_empty() {
        "none".to_owned()
    } else {
        required.iter().cloned().collect::<Vec<_>>().join(",")
    };
    write!(
        out,
        "\nTo allow exactly this version, run it with\n  --reviewed {fingerprint} --allow {allow}"
    )?;
    Ok(out)
}

#[test]
fn every_permission_has_a_description() {
    for method in crate::catalog::METHODS.iter() {
        let handle = crate::catalog::HANDLES
            .iter()
            .find(|(_, kind)| *kind == method.owner);
        if let Some((handle, _)) = handle {
            let key = format!("{handle}.{}", method.name);
            assert!(describe(&key).is_some(), "{key}");
        }
    }
}
