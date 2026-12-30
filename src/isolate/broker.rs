//! The worker never receives a workspace path or handle. The parent owns
//! grants, a second call counter, wait deadlines and all filesystem access.
use crate::{
    catalog, check, limits, permissions, privacy,
    runtime::{self, Data, Grants, ReadReply},
    syntax::{self, Ty},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};

const TASK: usize = 40 << 20;
const REQUEST: usize = 16 << 20;
const REPLY: usize = 128 << 20;

pub(crate) struct Channel {
    rx: Box<dyn Read>,
    tx: Box<dyn Write>,
}

impl Channel {
    pub fn new(rx: impl Read + 'static, tx: impl Write + 'static) -> Self {
        Self {
            rx: Box::new(rx),
            tx: Box::new(tx),
        }
    }
    fn send<T: Serialize>(&mut self, value: &T, limit: usize) -> Result<()> {
        let frame = crate::json::bounded(value, limit)?;
        self.tx
            .write_all(&u32::try_from(frame.len())?.to_le_bytes())?;
        self.tx.write_all(frame.as_bytes())?;
        self.tx.flush()?;
        Ok(())
    }
    fn receive<T: DeserializeOwned>(&mut self, limit: usize) -> Result<T> {
        let mut header = [0; 4];
        self.rx
            .read_exact(&mut header)
            .context("isolated worker disconnected")?;
        let size = u32::from_le_bytes(header) as usize;
        ensure!(size > 0 && size <= limit, "invalid isolation frame size");
        let mut bytes = vec![0; size];
        self.rx.read_exact(&mut bytes)?;
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid isolation frame"))
    }
    pub fn request(&mut self, op: &str, args: &[Data]) -> Result<ReadReply> {
        let call = Message::Call {
            method: op.into(),
            args: args.iter().cloned().map(Data::value).collect(),
        };
        self.send(&call, REQUEST)?;
        self.receive::<Result<ReadReply, String>>(REPLY)?
            .map_err(anyhow::Error::msg)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub source: String,
    pub args: String,
    pub inline: bool,
    pub strict: bool,
    pub compact: bool,
    pub exact: bool,
    pub calls: usize,
    pub steps: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Message {
    Call { method: String, args: Vec<Value> },
    Done(String),
    Error(String),
    Blocked,
}

fn checked_call(
    allowed: &permissions::Policy,
    method: &str,
    args: Vec<Value>,
) -> Result<Vec<Data>> {
    ensure!(
        allowed.contains(&format!("repo.{method}")),
        "ungranted isolated operation"
    );
    let spec = catalog::find("ReadDir", method)
        .filter(|method| method.isolated_read())
        .context("unknown isolated operation")?;
    ensure!(spec.args.len() == args.len(), "invalid isolated arguments");
    for ((_, ty, _), value) in spec.args.iter().zip(&args) {
        ensure!(
            match ty {
                Ty::String => value.is_string(),
                Ty::Int => value.is_i64(),
                Ty::Bool => value.is_boolean(),
                _ => false,
            },
            "invalid isolated argument type"
        );
    }
    Ok(args.into_iter().map(Data::from).collect())
}

pub fn serve(
    mut channel: Channel,
    task: &Task,
    grants: &Grants,
    allowed: &permissions::Policy,
    preview: bool,
    complete: bool,
) -> Result<Value> {
    channel.send(task, TASK)?;
    let mut left = grants.calls_left;
    let mut until = None;
    loop {
        match channel.receive::<Message>(REQUEST)? {
            Message::Call { method, args } => {
                limits::checkpoint();
                left = left
                    .checked_sub(1)
                    .context("toolkit call budget exhausted")?;
                let values = checked_call(allowed, &method, args)?;
                let reply = match runtime::repository(
                    grants, &method, &values, &mut until, preview, complete,
                ) {
                    Ok(value) => Ok(value),
                    Err(e) if e.is::<privacy::Blocked>() => return Err(e),
                    Err(e) => {
                        let text = format!("{e:#}");
                        privacy::text(&text)?;
                        ensure!(text.len() <= 4096, "isolated diagnostic too large");
                        Err(text)
                    }
                };
                channel.send(&reply, REPLY)?;
            }
            Message::Done(text) => {
                ensure!(text.len() <= 4096, "isolated answer too large");
                let value = crate::json::parse(text.as_bytes())
                    .map_err(|_| anyhow::anyhow!("invalid isolated answer"))?;
                privacy::Trace::Source.value(&value)?;
                return Ok(value);
            }
            Message::Blocked => return Err(privacy::Blocked::new("sensitiveData").into()),
            Message::Error(text) => {
                ensure!(text.len() <= 4096, "isolated diagnostic too large");
                privacy::text(&text)?;
                bail!("{text}")
            }
        }
    }
}

fn evaluate(task: Task, channel: Channel) -> Result<Value> {
    if task.strict {
        privacy::strict_mode();
    }
    let mut program = syntax::parse(&task.source, task.inline)?;
    check::builtins(&mut program.records)?;
    let (entry, result, contract) = check::check(&program)?;
    let methods = permissions::required(entry, &contract)?;
    ensure!(
        methods.iter().all(|key| catalog::isolated_read(key)),
        "worker requires read-only methods"
    );
    let data = runtime::arguments(&program, entry, &task.args)?;
    let grants = Grants {
        broker: Some(channel),
        exact_output: task.exact,
        max_steps: task.steps,
        calls_left: task.calls,
        ..Grants::default()
    };
    runtime::run(
        &program,
        &contract,
        entry,
        data,
        grants,
        result,
        task.compact,
    )
}

// Keep a separate writer for the final result. The runtime owns the RPC
// channel during evaluation and drops it before this final frame is sent.
pub fn worker(mut channel: Channel, final_out: impl Write + 'static) -> Result<()> {
    let task = channel.receive::<Task>(TASK)?;
    let result = evaluate(task, channel).and_then(|value| crate::json::bounded(&value, 4096));
    let reply = match result {
        Ok(answer) => Message::Done(answer),
        Err(e) if e.is::<privacy::Blocked>() => Message::Blocked,
        Err(e) => {
            let text = format!("{e:#}");
            if privacy::text(&text).is_err() {
                Message::Blocked
            } else if text.len() > 4096 {
                Message::Error("isolated diagnostic too large".into())
            } else {
                Message::Error(text)
            }
        }
    };
    Channel::new(std::io::empty(), final_out).send(&reply, REQUEST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cap_std::fs::Dir;
    use serde_json::json;
    use std::{fs, io::pipe};

    #[test]
    fn broker_rejects_wrong_methods_types_frames_and_budget_expansion() {
        let allowed = ["repo.read".to_owned()].into();
        for (method, args) in [
            ("read", vec![]),
            ("read", vec![json!(3)]),
            ("files", vec![json!("**/*")]),
            ("create", vec![json!("file"), json!("text")]),
        ] {
            assert!(checked_call(&allowed, method, args).is_err());
        }
        for frame in [vec![0; 4], vec![255; 4], vec![4, 0, 0, 0, b'{']] {
            let mut link = Channel::new(std::io::Cursor::new(frame), std::io::sink());
            assert!(link.receive::<Message>(REQUEST).is_err());
        }
        let (rx, tx) = pipe().unwrap();
        let mut fake = Channel::new(std::io::empty(), tx);
        fake.send(
            &Message::Call {
                method: "read".into(),
                args: vec![json!("a")],
            },
            REQUEST,
        )
        .unwrap();
        let task = job("return 1");
        let error = serve(
            Channel::new(rx, std::io::sink()),
            &task,
            &Grants::default(),
            &allowed,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("budget"));
    }

    fn job(source: &str) -> Task {
        Task {
            source: source.into(),
            args: "{}".into(),
            inline: false,
            strict: false,
            compact: false,
            exact: false,
            calls: 4,
            steps: 100,
        }
    }
    #[test]
    fn broker_runs_typed_reads_search_and_catch_without_a_worker_root() {
        let root = std::env::temp_dir().join(format!(
            "jialat-broker-{:x}",
            crate::toolkit::nonce().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a.txt"), "x\nx\n").unwrap();
        fs::write(root.join("b.json"), "[3,4]").unwrap();
        let check = |source: &str| {
            let (rx, tx) = pipe().unwrap();
            let (reader, writer) = pipe().unwrap();
            let handle = std::thread::spawn(move || {
                worker(Channel::new(reader, tx.try_clone().unwrap()), tx)
            });
            let grants = Grants {
                root: Some(Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap()),
                calls_left: 4,
                ..Grants::default()
            };
            let methods = ["repo.read".to_owned(), "repo.search".to_owned()].into();
            let answer = serve(
                Channel::new(rx, writer),
                &job(source),
                &grants,
                &methods,
                true,
                true,
            );
            let outcome = handle.join().unwrap();
            if answer.is_ok() {
                outcome.unwrap();
            }
            answer
        };
        assert_eq!(
            check("return repo.json<int[]>(\"b.json\").sum()").unwrap(),
            7
        );
        assert_eq!(
            check("return repo.search(\"x\",inFiles:\"a.txt\").count()").unwrap(),
            2
        );
        assert_eq!(check("let d = repo.read(\"missing\") catch e => repo.read(\"a.txt\")\nreturn d.text.lines().count()").unwrap(),2);
        assert!(check("return repo.files()").is_err());
        assert!(check("return repo.read(\".env\").text").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
