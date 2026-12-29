//! JSON-RPC over an engine's standard input and output, one message to a
//! line, with requests going both ways.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{process::ChildStdout, sync::oneshot};

use crate::{
    error::{HarnessError, HarnessResult},
    supervisor::{Messages, Supervised},
};

/// What an engine sends on its own. The calls come in the order the engine
/// wrote, each before anything later is read, so they must not wait. The
/// answer to a [`Peer::call`] is delivered after every message before it.
pub(crate) trait Incoming: Send + Sync + 'static {
    fn notification(self: Arc<Self>, method: &str, params: Value);
    /// Must be answered with [`Peer::reply`] or [`Peer::refuse`].
    fn request(self: Arc<Self>, id: Value, method: &str, params: Value);
    /// The engine will send nothing more.
    fn closed(self: Arc<Self>);
}

type Waiting = HashMap<u64, oneshot::Sender<HarnessResult<Value>>>;

pub(crate) struct Peer {
    pub process: Arc<Supervised>,
    /// None once the engine is gone.
    waiting: Mutex<Option<Waiting>>,
    next_id: AtomicU64,
    /// Messages say `"jsonrpc": "2.0"`; the Codex app server leaves it out.
    versioned: bool,
}

impl Peer {
    pub fn new(process: Arc<Supervised>, versioned: bool) -> Arc<Self> {
        Arc::new(Self {
            process,
            waiting: Mutex::new(Some(HashMap::new())),
            next_id: AtomicU64::new(1),
            versioned,
        })
    }

    /// Reads messages for `incoming` until the engine ends its output.
    /// Neither is kept alive by it: a session that is dropped stops its
    /// engine.
    pub fn listen(
        self: &Arc<Self>,
        mut messages: Messages<ChildStdout>,
        incoming: &Arc<impl Incoming>,
    ) {
        let peer = Arc::downgrade(self);
        let incoming = Arc::downgrade(incoming);
        tokio::spawn(async move {
            while let Some(mut message) = messages.next().await {
                let (Some(peer), Some(incoming)) = (peer.upgrade(), incoming.upgrade()) else {
                    return;
                };
                let id = message.get("id").filter(|id| !id.is_null()).cloned();
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                match (method, id) {
                    (Some(method), Some(id)) => {
                        incoming.request(id, &method, message["params"].take());
                    }
                    (Some(method), None) => {
                        incoming.notification(&method, message["params"].take());
                    }
                    (None, Some(id)) => peer.answered(&id, &mut message),
                    (None, None) => {}
                }
            }
            let Some(peer) = peer.upgrade() else { return };
            // A process that closed its output is of no more use; its exit
            // also completes what standard error says about it.
            peer.process.terminate().await;
            let waiting = peer.waiting.lock().take().unwrap_or_default();
            for (_, waiting) in waiting {
                let _ = waiting.send(Err(peer.process.exited_error()));
            }
            if let Some(incoming) = incoming.upgrade() {
                incoming.closed();
            }
        });
    }

    fn answered(&self, id: &Value, message: &mut Value) {
        let waiting = id.as_u64().and_then(|id| {
            self.waiting
                .lock()
                .as_mut()
                .and_then(|waiting| waiting.remove(&id))
        });
        let Some(waiting) = waiting else { return };
        let answer = match message.get("error").filter(|error| !error.is_null()) {
            Some(error) => Err(refused(error)),
            None => Ok(message["result"].take()),
        };
        let _ = waiting.send(answer);
    }

    fn send(&self, mut message: Value) -> HarnessResult<()> {
        if self.versioned {
            message["jsonrpc"] = json!("2.0");
        }
        self.process.send(&message)
    }

    /// Sends a request and waits for its answer, however long it takes.
    pub async fn call(&self, method: &str, params: Value) -> HarnessResult<Value> {
        self.begin(method, params)?
            .await
            .unwrap_or_else(|_| Err(self.process.exited_error()))
    }

    /// Sends a request now; its answer comes through the receiver.
    pub fn begin(
        &self,
        method: &str,
        params: Value,
    ) -> HarnessResult<oneshot::Receiver<HarnessResult<Value>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, receiver) = oneshot::channel();
        match self.waiting.lock().as_mut() {
            Some(waiting) => waiting.insert(id, answer),
            None => return Err(self.process.exited_error()),
        };
        let sent = self.send(json!({"id": id, "method": method, "params": params}));
        if let Err(error) = sent {
            if let Some(waiting) = self.waiting.lock().as_mut() {
                waiting.remove(&id);
            }
            return Err(error);
        }
        Ok(receiver)
    }

    /// [`Self::call`], giving up after `limit`.
    pub async fn call_within(
        &self,
        limit: Duration,
        method: &'static str,
        params: Value,
    ) -> HarnessResult<Value> {
        tokio::time::timeout(limit, self.call(method, params))
            .await
            .unwrap_or_else(|_| {
                Err(HarnessError::Timeout {
                    engine: self.process.engine().to_owned(),
                    waiting_for: method,
                })
            })
    }

    pub fn notify(&self, method: &str, params: Value) -> HarnessResult<()> {
        self.send(json!({"method": method, "params": params}))
    }

    pub fn reply(&self, id: &Value, result: Value) {
        // Nobody is left to tell when the engine is gone.
        let _ = self.send(json!({"id": id, "result": result}));
    }

    pub fn refuse(&self, id: &Value, code: i64, message: &str) {
        let _ = self.send(json!({"id": id, "error": {"code": code, "message": message}}));
    }
}

fn refused(error: &Value) -> HarnessError {
    let message = error["message"].as_str().unwrap_or_default();
    // Many agents say "Internal error" and put the reason in `data`.
    let detail = match &error["data"] {
        Value::String(text) => Some(text.as_str()),
        data => ["details", "message", "error"]
            .into_iter()
            .find_map(|key| data[key].as_str()),
    }
    .filter(|detail| !detail.is_empty() && !message.contains(detail));
    HarnessError::Refused {
        code: error["code"].as_i64().unwrap_or_default(),
        message: haarness_core::redact::text(&match (message, detail) {
            ("", Some(detail)) => detail.to_owned(),
            ("", None) => "The request failed".to_owned(),
            (message, Some(detail)) => format!("{message}: {detail}"),
            (message, None) => message.to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_carries_the_reason_the_engine_gave() {
        let text = |error: Value| refused(&error).to_string();
        assert_eq!(
            text(
                json!({"code": -32603, "message": "Internal error", "data": {"details": "no quota"}})
            ),
            "Internal error: no quota"
        );
        assert_eq!(text(json!({"message": "Nope", "data": "Nope"})), "Nope");
        assert_eq!(text(json!({})), "The request failed");
    }
}
