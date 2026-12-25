//! For agents that start a program and talk to it over its input and output:
//! passes their messages on to the running Zephium and brings back the
//! answers. One line is one message, and nothing else is ever written to the
//! output.
//!
//! While Zephium is closed it answers what needs no browser by itself, so
//! that opening an agent does not open Zephium. Only a call to a tool does.
use std::collections::HashMap;
use std::io::{self, Write};
use std::pin::pin;
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::protocol::{error, INVALID_REQUEST, PARSE_ERROR};
use crate::{locked, MAX_MESSAGE_BYTES};

mod client;
mod relay;
mod source;

use relay::{Relay, Trouble};
pub use source::{from_environment, Connection, Problem, Source, Wake};

/// Below the server's own limit on connections, so notes still get through.
const MAX_REQUESTS: usize = 20;
const MAX_NOTES: usize = 8;
const QUEUED_LINES: usize = 32;
const LAST_WORDS: Duration = Duration::from_secs(2);

/// Runs until the agent closes `stdin` or stops reading `stdout`, then ends
/// the session. Calls that are still running at that point are cancelled.
pub async fn run<R: AsyncRead, W: AsyncWrite>(
    source: Arc<dyn Source>,
    stdin: R,
    stdout: W,
) -> io::Result<()> {
    let relay = Arc::new(Relay::new(source));
    let (output, lines) = mpsc::channel(QUEUED_LINES);
    let mut reading = Box::pin(read_messages(stdin, relay.clone(), output));
    let mut writing = pin!(write_lines(stdout, lines));
    let result = tokio::select! {
        read = &mut reading => {
            // The senders are gone, so the writer ends once it is through.
            let _ = timeout(LAST_WORDS, &mut writing).await;
            read
        }
        // Nobody reads the answers any more. That is an ordinary way to end.
        _ = &mut writing => Ok(()),
    };
    // Hangs up on every call that is still running.
    drop(reading);
    let _ = timeout(LAST_WORDS, relay.close()).await;
    result
}

/// For the person, or the agent's log. Never fails: the other end of the
/// error output may be closed.
fn note(text: &str) {
    let _ = writeln!(io::stderr(), "zephium: {text}");
}

async fn write_lines<W: AsyncWrite>(stdout: W, mut lines: mpsc::Receiver<Value>) -> io::Result<()> {
    let mut stdout = pin!(stdout);
    while let Some(line) = lines.recv().await {
        // Compact JSON has no line breaks inside.
        let mut line = line.to_string();
        line.push('\n');
        stdout.write_all(line.as_bytes()).await?;
        stdout.flush().await?;
    }
    Ok(())
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    End,
}

/// Reads one line without ever holding more than a message may have.
async fn read_line<R: AsyncBufRead + Unpin>(input: &mut R) -> io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = input.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(match (too_long, line.is_empty()) {
                (true, _) => Line::TooLong,
                (false, true) => Line::End,
                (false, false) => Line::Text(line),
            });
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        too_long = too_long || line.len() + part.len() > MAX_MESSAGE_BYTES;
        if !too_long {
            line.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        input.consume(used);
        if end.is_some() {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(line)
            });
        }
    }
}

async fn read_messages<R: AsyncRead>(
    stdin: R,
    relay: Arc<Relay>,
    output: mpsc::Sender<Value>,
) -> io::Result<()> {
    let mut input = pin!(BufReader::new(stdin));
    let mut calls = Calls::new(relay, output);
    loop {
        let message = match read_line(&mut input).await? {
            Line::End => return Ok(()),
            Line::TooLong => {
                calls
                    .say(error(
                        Value::Null,
                        INVALID_REQUEST,
                        "The message is longer than 1 MiB.",
                    ))
                    .await;
                continue;
            }
            Line::Text(line) if line.iter().all(u8::is_ascii_whitespace) => continue,
            Line::Text(line) => serde_json::from_slice::<Value>(&line),
        };
        match message {
            Ok(message) => calls.take(message).await,
            Err(_) => {
                calls
                    .say(error(
                        Value::Null,
                        PARSE_ERROR,
                        "The message is not valid JSON.",
                    ))
                    .await;
            }
        }
    }
}

/// The requests that wait for an answer, and what it takes to stop them.
#[derive(Clone, Default)]
struct Waiting(Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>);

impl Waiting {
    /// `None` when a request with this id is already waiting.
    fn add(&self, id: &Value) -> Option<(Place, oneshot::Receiver<()>)> {
        let key = id.to_string();
        let mut waiting = locked(&self.0);
        if waiting.contains_key(&key) {
            return None;
        }
        let (stop, stopped) = oneshot::channel();
        waiting.insert(key.clone(), stop);
        let place = Place {
            waiting: self.clone(),
            key,
        };
        Some((place, stopped))
    }

    /// Leaves the entry for [`Place`] to remove; a closed channel is harmless.
    fn stop(&self, id: &Value) {
        let key = id.to_string();
        let mut waiting = locked(&self.0);
        if let Some(entry) = waiting.get_mut(&key) {
            let (spent, _) = oneshot::channel();
            let _ = std::mem::replace(entry, spent).send(());
        }
    }
}

struct Place {
    waiting: Waiting,
    key: String,
}

impl Drop for Place {
    fn drop(&mut self) {
        locked(&self.waiting.0).remove(&self.key);
    }
}

struct Calls {
    relay: Arc<Relay>,
    output: mpsc::Sender<Value>,
    waiting: Waiting,
    requests: Arc<Semaphore>,
    notes: Arc<Semaphore>,
    /// Dropping it hangs up on everything that is still running.
    tasks: JoinSet<()>,
}

impl Calls {
    fn new(relay: Arc<Relay>, output: mpsc::Sender<Value>) -> Self {
        Self {
            relay,
            output,
            waiting: Waiting::default(),
            requests: Arc::new(Semaphore::new(MAX_REQUESTS)),
            notes: Arc::new(Semaphore::new(MAX_NOTES)),
            tasks: JoinSet::new(),
        }
    }

    async fn say(&self, answer: Value) {
        // When the writer has stopped, `run` is about to end as well.
        let _ = self.output.send(answer).await;
    }

    async fn take(&mut self, message: Value) {
        while self.tasks.try_join_next().is_some() {}
        let ids = request_ids(&message);
        if ids.is_empty() {
            return self.pass_on(message);
        }
        if method(&message) == Some("initialize") {
            // Whatever comes next belongs to the session this one opens.
            if let Some(answer) = answered(&self.relay, &message, &ids).await {
                self.say(answer).await;
            }
            return;
        }
        let Ok(permit) = self.requests.clone().try_acquire_owned() else {
            return self
                .say(refusal(
                    &message,
                    &ids,
                    "Too many calls at once. Wait for some to finish.",
                ))
                .await;
        };
        // A batch is stopped by the server, which knows its parts.
        let place = match message.get("id") {
            Some(id) => match self.waiting.add(id) {
                Some(place) => Some(place),
                None => {
                    return self
                        .say(refusal(
                            &message,
                            &ids,
                            "A call with this id is still running.",
                        ))
                        .await
                }
            },
            None => None,
        };
        let (relay, output) = (self.relay.clone(), self.output.clone());
        self.tasks.spawn(async move {
            let _permit = permit;
            let answer = answered(&relay, &message, &ids);
            let answer = match place {
                Some((_place, stopped)) => tokio::select! {
                    biased;
                    // Dropping the request hangs up, which also stops a call
                    // whose cancellation would have arrived before it.
                    _ = stopped => None,
                    answer = answer => answer,
                },
                None => answer.await,
            };
            if let Some(answer) = answer {
                let _ = output.send(answer).await;
            }
        });
    }

    /// Notifications never get an answer, whatever happens to them.
    fn pass_on(&mut self, message: Value) {
        // Alone, or several in a batch.
        let notes = message.as_array().map_or(from_ref(&message), Vec::as_slice);
        if !notes.iter().any(|note| method(note).is_some()) {
            return;
        }
        for note in notes {
            if method(note) == Some("notifications/cancelled") {
                if let Some(id) = note.pointer("/params/requestId") {
                    self.waiting.stop(id);
                }
            }
        }
        let Ok(permit) = self.notes.clone().try_acquire_owned() else {
            return note("a notification was dropped, too many at once");
        };
        let relay = self.relay.clone();
        self.tasks.spawn(async move {
            let _permit = permit;
            let _ = relay.deliver(&message).await;
        });
    }
}

fn method(message: &Value) -> Option<&str> {
    message.get("method").and_then(Value::as_str)
}

/// The ids that expect an answer: one, or several for a batch.
fn request_ids(message: &Value) -> Vec<Value> {
    let id = |message: &Value| {
        message
            .get("method")
            .and(message.get("id"))
            .filter(|id| id.is_string() || id.is_number())
            .cloned()
    };
    match message {
        Value::Array(messages) => messages.iter().filter_map(id).collect(),
        message => id(message).into_iter().collect(),
    }
}

/// The answer to give the agent; every problem becomes one it can read.
async fn answered(relay: &Relay, message: &Value, ids: &[Value]) -> Option<Value> {
    match relay.deliver(message).await {
        Ok(answer) => answer.map(|answer| addressed(message, ids, answer)),
        Err(trouble) => {
            let text = trouble.sentence();
            note(text);
            Some(refusal(message, ids, text))
        }
    }
}

/// The server refuses some requests without looking at their id, and answers
/// a refused batch only once. An agent waits forever for an answer that does
/// not carry the id it sent, so the refusal is given to every request.
fn addressed(message: &Value, ids: &[Value], mut answer: Value) -> Value {
    if answer.is_array() || (!message.is_array() && answer.get("id") == ids.first()) {
        return answer;
    }
    let Some(refused) = answer.get_mut("error").map(Value::take) else {
        return refusal(message, ids, Trouble::Odd.sentence());
    };
    let code = refused.get("code").and_then(Value::as_i64);
    let text = refused.get("message").and_then(Value::as_str);
    refused_with(
        message,
        ids,
        code.unwrap_or(SERVER_ERROR),
        text.unwrap_or_default(),
    )
}

/// The first of the codes JSON-RPC leaves to the server.
const SERVER_ERROR: i64 = -32000;

fn refusal(message: &Value, ids: &[Value], text: &str) -> Value {
    refused_with(message, ids, SERVER_ERROR, text)
}

fn refused_with(message: &Value, ids: &[Value], code: i64, text: &str) -> Value {
    let mut errors = ids.iter().map(|id| error(id.clone(), code, text));
    if message.is_array() {
        errors.collect()
    } else {
        errors.next().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn lines_are_bounded_and_the_next_one_still_reads() {
        let mut input = b"one\n\n".to_vec();
        input.extend(vec![b'x'; MAX_MESSAGE_BYTES + 1]);
        input.extend(b"\ntwo\nlast");
        let mut input = BufReader::new(input.as_slice());
        let mut read = Vec::new();
        loop {
            read.push(match read_line(&mut input).await.unwrap() {
                Line::Text(line) => String::from_utf8(line).unwrap(),
                Line::TooLong => "too long".into(),
                Line::End => break,
            });
        }
        assert_eq!(read, ["one", "", "too long", "two", "last"]);
    }

    #[test]
    fn a_refusal_answers_every_request_and_nothing_else() {
        let one = json!({"id": 1, "method": "ping"});
        let ids = request_ids(&one);
        assert_eq!(refusal(&one, &ids, "No.")["id"], 1);
        let batch = json!([one, {"method": "notifications/initialized"}, {"id": "b", "method": "ping"}, {"id": 3, "result": {}}]);
        let ids = request_ids(&batch);
        assert_eq!(ids, [json!(1), json!("b")]);
        assert_eq!(refusal(&batch, &ids, "No.").as_array().unwrap().len(), 2);
    }
}
