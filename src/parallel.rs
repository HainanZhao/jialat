//! A joined scope owns its work queue. Workers share only checked inputs,
//! call states and the cancellation decision. Language frames stay local.
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Pending,
    Running,
    Unknown,
    Replied,
    ToolError,
    Completed,
    Failed,
    Cancelled,
    Discarded,
}

#[derive(Default)]
struct Queue {
    next: usize,
    stopped: bool,
    states: Vec<State>,
}

type Group = Arc<Mutex<Queue>>;
static LAST: Mutex<Option<Group>> = Mutex::new(None);

pub fn reset() {
    *LAST.lock().unwrap() = None;
}

pub fn started() -> usize {
    LAST.lock()
        .unwrap()
        .as_ref()
        .map_or(0, |group| group.lock().unwrap().next)
}

pub fn last() -> Option<Value> {
    let group = LAST.lock().unwrap().clone()?;
    let queue = group.lock().unwrap();
    Some(json!(queue.states))
}

#[derive(Clone)]
pub struct Call {
    group: Group,
    index: usize,
}

impl Call {
    // Linearize the decision to send against cancellation, including late
    // discovery replies after a provider has already timed out.
    pub fn dispatch(&self) -> Result<()> {
        crate::limits::checkpoint();
        let mut group = self.group.lock().unwrap();
        if group.stopped && group.states[self.index] == State::Running {
            group.states[self.index] = State::Cancelled;
        }
        ensure!(
            !group.stopped && group.states[self.index] == State::Running,
            "parallel call cancelled"
        );
        group.states[self.index] = State::Unknown;
        Ok(())
    }

    pub fn replied(&self) {
        let mut group = self.group.lock().unwrap();
        if group.states[self.index] == State::Unknown {
            group.states[self.index] = State::Replied;
        }
    }

    pub fn tool_error(&self) {
        self.group.lock().unwrap().states[self.index] = State::ToolError;
    }

    fn finish(&self, success: bool) {
        let mut group = self.group.lock().unwrap();
        let state = &mut group.states[self.index];
        if success {
            if *state != State::ToolError {
                *state = State::Completed;
            }
        } else {
            *state = match *state {
                State::Unknown => State::Unknown,
                State::Replied => State::Discarded,
                State::Cancelled => State::Cancelled,
                _ => State::Failed,
            };
            group.stopped = true;
        }
    }
}

pub fn run<T: Send>(
    count: usize,
    workers: usize,
    execute: impl Fn(usize, &Call) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    let group = Arc::new(Mutex::new(Queue {
        states: vec![State::Pending; count],
        ..Default::default()
    }));
    *LAST.lock().unwrap() = Some(group.clone());
    let mut results = Vec::with_capacity(count);
    let joined = std::thread::scope(|scope| -> Result<()> {
        let mut threads = Vec::new();
        for _ in 0..workers.min(count) {
            let worker = || {
                let mut done = Vec::new();
                loop {
                    let index = {
                        let mut queue = group.lock().unwrap();
                        if queue.stopped || queue.next == count {
                            break;
                        }
                        let index = queue.next;
                        queue.next += 1;
                        queue.states[index] = State::Running;
                        index
                    };
                    let call = Call {
                        group: group.clone(),
                        index,
                    };
                    let result = execute(index, &call);
                    call.finish(result.is_ok());
                    done.push((index, result));
                }
                done
            };
            match std::thread::Builder::new().spawn_scoped(scope, worker) {
                Ok(thread) => threads.push(thread),
                Err(error) => {
                    group.lock().unwrap().stopped = true;
                    return Err(error.into());
                }
            }
        }
        for thread in threads {
            results.extend(
                thread
                    .join()
                    .map_err(|_| anyhow::anyhow!("parallel worker stopped"))?,
            );
        }
        Ok(())
    });
    let mut queue = group.lock().unwrap();
    let next = queue.next;
    queue.states[next..].fill(State::Cancelled);
    joined?;
    // A sibling cancelled during discovery can precede the original failure.
    results.retain(|(i, _)| queue.states[*i] != State::Cancelled);
    drop(queue);
    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}
