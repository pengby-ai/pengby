//! What keeps a connector that is turned on from reaching Pengby Cloud.
//!
//! While approvals are on Yolo a connector keeps running but holds no link:
//! whoever got in from outside could have anything run here unasked. It
//! records why in its identity, where status answers find it, and connects
//! by itself once approvals ask again.
use super::{Paths, remote_cloud::Target};
use anyhow::Result;
use haarness_protocol::ApprovalMode;
use haarness_server::remote::SharingHold;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

/// How often the settings and the shared chat are asked again: soon enough
/// that a link does not outlive the switch to Yolo by more than a moment.
pub(crate) const RECHECK: Duration = Duration::from_millis(500);

/// What this computer's own settings hold back. They are read first, as a
/// server takes a new default over a moment after it is saved. Settings that
/// cannot be read decide nothing: the server keeps to its last good ones.
pub(crate) fn by_settings(paths: &Paths) -> Option<SharingHold> {
    crate::jsonconfig::global_approval_mode(paths.config_dir())
        .ok()
        .and_then(SharingHold::of)
}

/// What a server's `/v1/info` holds back: the default it gives new chats.
pub(crate) fn by_server(info: &Value) -> Option<SharingHold> {
    SharingHold::of(mode(&info["defaultApprovalMode"])?)
}

fn mode(value: &Value) -> Option<ApprovalMode> {
    serde_json::from_value(value.clone()).ok()
}

/// What a shared chat's own mode holds back. A server from before chats had
/// modes of their own does not know the question.
pub(crate) async fn by_chat(
    http: &reqwest::Client,
    target: &Target,
) -> Result<Option<SharingHold>> {
    let Some(thread) = target.thread else {
        return Ok(None);
    };
    let response = http
        .get(format!("{}/v1/threads/{thread}/approval-mode", target.url))
        .bearer_auth(&target.token)
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let chat: Value = response.error_for_status()?.json().await?;
    Ok(mode(&chat["mode"]).and_then(SharingHold::of))
}

/// Returns once something starts to hold sharing back, to end a live link. A
/// server that does not answer is the link's own to notice.
pub(crate) async fn begins(paths: &Paths, http: &reqwest::Client, target: &Target) {
    loop {
        if by_settings(paths).is_some() || matches!(by_chat(http, target).await, Ok(Some(_))) {
            return;
        }
        tokio::time::sleep(RECHECK).await;
    }
}

/// What a connector's identity says holds it back.
pub(crate) fn recorded(identity: &Value) -> Option<SharingHold> {
    serde_json::from_value(identity[SharingHold::FIELD].clone()).ok()
}

/// Puts `hold` in an identity, or takes an earlier one out; whether that
/// changed it.
pub(crate) fn note(identity: &mut Value, hold: Option<SharingHold>) -> bool {
    let Some(fields) = identity.as_object_mut() else {
        return false;
    };
    match hold {
        Some(hold) => {
            let reason = json!(hold);
            fields.insert(SharingHold::FIELD.into(), reason.clone()) != Some(reason)
        }
        None => fields.remove(SharingHold::FIELD).is_some(),
    }
}

/// The connector's own account of what holds it back.
pub(crate) struct Holding<'a> {
    file: &'a Path,
    now: Option<SharingHold>,
}
impl<'a> Holding<'a> {
    pub(crate) const fn new(file: &'a Path, now: Option<SharingHold>) -> Self {
        Self { file, now }
    }

    /// Takes over what holds sharing back now: a change is recorded in the
    /// identity and said once.
    pub(crate) fn set(&mut self, hold: Option<SharingHold>) -> Result<()> {
        if self.now == hold {
            return Ok(());
        }
        if let Some(mut identity) = super::remote_cloud::read_identity(self.file)
            && note(&mut identity, hold)
        {
            super::write_private_json(self.file, &identity)?;
        }
        self.now = hold;
        match hold {
            Some(hold) => eprintln!("{}", hold.message()),
            None => eprintln!("Approvals ask again. Sharing goes on."),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haarness-hold-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_yolo_holds_sharing_back_and_an_unknown_mode_does_not() {
        for (mode, held) in [
            (json!("yolo"), Some(SharingHold::Yolo)),
            (json!("auto"), None),
            (json!("review"), None),
            (json!("someday"), None),
            (Value::Null, None),
        ] {
            assert_eq!(
                by_server(&json!({ "defaultApprovalMode": mode })),
                held,
                "{mode}"
            );
        }
        assert_eq!(by_server(&json!({})), None);
    }

    #[test]
    fn the_settings_hold_sharing_back_until_they_ask_again() {
        let root = scratch("settings");
        let paths = Paths::new(Some(&root)).unwrap();
        std::fs::create_dir_all(paths.config_dir()).unwrap();
        assert_eq!(by_settings(&paths), None);
        let settings = paths.config_dir().join("config.toml");
        std::fs::write(&settings, "[defaults]\napproval_mode = \"yolo\"\n").unwrap();
        assert_eq!(by_settings(&paths), Some(SharingHold::Yolo));
        // Half-written settings say nothing; the running server still does.
        std::fs::write(&settings, "[defaults\n").unwrap();
        assert_eq!(by_settings(&paths), None);
        std::fs::write(&settings, "[defaults]\napproval_mode = \"review\"\n").unwrap();
        assert_eq!(by_settings(&paths), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_hold_is_recorded_once_and_leaves_no_trace() {
        let root = scratch("identity");
        let file = root.join("remote-a.json");
        let identity = json!({"id": "h1", "registered": true});
        super::super::write_private_json(&file, &identity).unwrap();
        let read = || crate::remote_cloud::read_identity(&file).unwrap();

        let mut holding = Holding::new(&file, None);
        holding.set(Some(SharingHold::Yolo)).unwrap();
        assert_eq!(read()["sharingBlockedReason"], "yolo");
        assert_eq!(recorded(&read()), Some(SharingHold::Yolo));
        assert_eq!(read()["registered"], true);
        holding.set(None).unwrap();
        assert_eq!(read(), identity);

        // A reason only a later version knows is no reason this one can give.
        assert_eq!(recorded(&json!({"sharingBlockedReason": "eclipse"})), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn a_shared_chat_is_held_back_by_its_own_mode() {
        use axum::{Json, Router, routing::get};
        let chat = uuid::Uuid::now_v7();
        let mode = std::sync::Arc::new(parking_lot::Mutex::new("auto"));
        let served = mode.clone();
        let app = Router::new().route(
            &format!("/v1/threads/{chat}/approval-mode"),
            get(move || {
                let served = served.clone();
                async move { Json(json!({ "mode": *served.lock() })) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let serving = tokio::spawn(async move { axum::serve(listener, app).await });
        let target = |thread| Target {
            url: url.clone(),
            token: "fixture".into(),
            project: "p1".into(),
            thread,
        };
        let http = reqwest::Client::new();
        assert_eq!(by_chat(&http, &target(Some(chat))).await.unwrap(), None);
        // An older server has no such question to answer.
        let unknown = Some(uuid::Uuid::now_v7());
        assert_eq!(by_chat(&http, &target(unknown)).await.unwrap(), None);

        let root = scratch("chat");
        let paths = Paths::new(Some(&root)).unwrap();
        let shared = target(Some(chat));
        let link = begins(&paths, &http, &shared);
        tokio::pin!(link);
        assert!(
            tokio::time::timeout(RECHECK / 2, &mut link).await.is_err(),
            "nothing holds the chat back yet"
        );
        *mode.lock() = "yolo";
        tokio::time::timeout(Duration::from_secs(10), &mut link)
            .await
            .expect("Yolo ends the link");
        assert_eq!(
            by_chat(&http, &shared).await.unwrap(),
            Some(SharingHold::Yolo)
        );
        // A whole computer is held back by its default alone.
        assert_eq!(by_chat(&http, &target(None)).await.unwrap(), None);
        serving.abort();
        std::fs::remove_dir_all(root).unwrap();
    }
}
