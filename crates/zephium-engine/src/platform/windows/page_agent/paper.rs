//! A page as a PDF, written piece by piece: whole it could be a hundred
//! megabytes, and copying those would hold up the interface.

use std::cell::Cell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};

use super::{untaken, Run};
use crate::page_agent::{self, Answer, PageAgentFailure, PageAgentReply};
use crate::platform::imp::page_script::call;
use crate::platform::imp::schedule_browser_timeout;

const UNWRITTEN: &str = "The PDF could not be written to the download folder.";
const PIECE: usize = 512 * 1024;
const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// How many pieces may wait for the disk.
const WAITING: usize = 8;

/// Holds the answer once every piece was handed over: whoever asked is told
/// when all is written.
type Whole = Arc<Mutex<Option<Answer>>>;

/// The browser's end of the paper, closed whatever becomes of it.
struct Paper {
    run: Rc<Run>,
    stream: String,
    pieces: SyncSender<String>,
    whole: Whole,
    asked: Cell<u64>,
}

impl Drop for Paper {
    fn drop(&mut self) {
        let _ = call(
            &self.run.core,
            "IO.close",
            json!({ "handle": self.stream }),
            |_| {},
        );
    }
}

pub(super) fn save(run: &Rc<Run>, folder: PathBuf) {
    run.ask("state", json!({}), move |run, state| {
        if state.get("ready_state").and_then(Value::as_str) == Some("loading") {
            return run.fail(untaken("The page is still loading. Wait for it first."));
        }
        let title = state.get("title").and_then(Value::as_str);
        let title = title.unwrap_or_default().to_owned();
        let how = json!({
            "printBackground": true, "preferCSSPageSize": true, "transferMode": "ReturnAsStream",
        });
        run.send("Page.printToPDF", how, move |run, printed| {
            let stream = printed
                .as_ref()
                .and_then(|printed| printed.get("stream"))
                .and_then(Value::as_str);
            let Some(stream) = stream else {
                return run.fail(untaken("The page could not be made into a PDF."));
            };
            let (pieces, written) = sync_channel(WAITING);
            let whole = Whole::default();
            let paper = Rc::new(Paper {
                run: run.clone(),
                stream: stream.to_owned(),
                pieces,
                whole: whole.clone(),
                asked: Cell::new(0),
            });
            if !run.still() {
                return;
            }
            let writer = std::thread::Builder::new()
                .name("page-agent-pdf".into())
                .spawn(move || write(&folder, &title, &written, &whole));
            if writer.is_err() {
                return run.fail(PageAgentFailure::Unavailable);
            }
            next(&paper);
        });
    });
}

fn next(paper: &Rc<Paper>) {
    let own = paper.clone();
    let wanted = json!({ "handle": paper.stream, "size": PIECE });
    paper.run.send("IO.read", wanted, move |run, read| {
        if !run.still() {
            return;
        }
        let end = read.as_ref().and_then(|read| read.get("eof")) == Some(&Value::Bool(true));
        let plain =
            read.as_ref().and_then(|read| read.get("base64Encoded")) != Some(&Value::Bool(true));
        let Some(Value::String(data)) =
            read.and_then(|mut read| read.get_mut("data").map(Value::take))
        else {
            return run.fail(untaken("The PDF could not be read."));
        };
        own.asked.set(own.asked.get() + data.len() as u64 * 3 / 4);
        if own.asked.get() > MAX_BYTES || (plain && !data.is_empty()) {
            return run.fail(untaken("The page is too large for a PDF."));
        }
        put(&own, data, end);
    });
}

/// Hands a piece to the disk, waiting a moment when it is behind.
fn put(paper: &Rc<Paper>, piece: String, end: bool) {
    match paper.pieces.try_send(piece) {
        Ok(()) if end => {
            // The pieces end once the paper is let go, right after this.
            if let (Some(answer), Ok(mut whole)) = (paper.run.close(), paper.whole.lock()) {
                *whole = Some(answer);
            }
        }
        Ok(()) => next(paper),
        Err(TrySendError::Disconnected(_)) => {
            paper.run.fail(untaken(UNWRITTEN));
        }
        Err(TrySendError::Full(piece)) => {
            let own = paper.clone();
            let later = schedule_browser_timeout(Duration::from_millis(50), move || {
                if own.run.still() {
                    put(&own, piece, end);
                }
            });
            match later {
                // Only the guard that would cancel it is let go here.
                Some(timer) => std::mem::forget(timer),
                None => paper.run.fail(PageAgentFailure::Unavailable),
            }
        }
    }
}

/// Writes the pieces as they come. A file that was not finished is removed.
fn write(folder: &Path, title: &str, pieces: &Receiver<String>, whole: &Whole) {
    let Some((mut file, path, name)) = page_agent::new_pdf(folder, title) else {
        return;
    };
    let mut bytes = Some(0);
    while let Ok(piece) = pieces.recv() {
        let piece = base64::engine::general_purpose::STANDARD.decode(piece);
        let piece = piece.ok().filter(|piece| file.write_all(piece).is_ok());
        bytes = bytes.zip(piece).map(|(bytes, piece)| bytes + piece.len());
        if bytes.is_none() {
            break;
        }
    }
    let answer = whole.lock().ok().and_then(|mut whole| whole.take());
    let bytes = bytes.filter(|bytes| *bytes > 0 && answer.is_some() && file.sync_all().is_ok());
    drop(file);
    if bytes.is_none() {
        let _ = std::fs::remove_file(&path);
    }
    if let Some(answer) = answer {
        answer.give(match bytes {
            Some(bytes) => Ok(PageAgentReply::Value(
                json!({ "name": name, "bytes": bytes }),
            )),
            None => Err(untaken(UNWRITTEN)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_is_written_whole_or_not_at_all() {
        let folder = tempfile::tempdir().unwrap();
        let data = || base64::engine::general_purpose::STANDARD.encode("%PDF");
        for name in ["a-b.pdf", "a-b (2).pdf"] {
            let (tell, told) = std::sync::mpsc::channel();
            let answer = Answer::new(move |reply| tell.send(reply).unwrap());
            let (send, pieces) = sync_channel(4);
            for piece in [data(), data()] {
                send.send(piece).unwrap();
            }
            drop(send);
            let whole = Arc::new(Mutex::new(Some(answer)));
            write(folder.path(), "a/b", &pieces, &whole);
            let wanted = PageAgentReply::Value(json!({ "name": name, "bytes": 8 }));
            assert!(told.recv().unwrap() == Ok(wanted));
            assert_eq!(
                std::fs::read(folder.path().join(name)).unwrap(),
                b"%PDF%PDF"
            );
        }
        // Nobody finished it.
        let (send, pieces) = sync_channel(4);
        send.send(data()).unwrap();
        drop(send);
        write(folder.path(), "half", &pieces, &Whole::default());
        assert!(!folder.path().join("half.pdf").exists());
    }
}
