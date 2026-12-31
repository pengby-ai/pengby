//! `/followups`: what the project keeps for later. Noting one takes a line
//! and leaves the chat as it is; the list gives each a chat of its own.

use anyhow::Result;
use haarness_protocol::{
    FollowUp, FollowUpCreateRequest, FollowUpStatus, FollowUpUpdateRequest, follow_up_number,
};

use crate::api::{ApiClient, GONE, refusal_status};
use crate::state::{App, OptionEntry, OptionsKind, Overlay};

const USAGE: &str = "Usage: /followups [add <text> | done|dismiss|start FU-1]";

/// What `/followups <arguments>` asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    List,
    Add(String),
    Mark(String, FollowUpStatus),
    Start(String),
}

pub(crate) fn parse(arguments: &str) -> Option<Asked> {
    let (action, rest) = arguments
        .split_once(char::is_whitespace)
        .map_or((arguments, ""), |(action, rest)| (action, rest.trim()));
    let one = || {
        follow_up_number(rest)
            .map(|number| format!("FU-{number}"))
            // `/followups done 3` is as clear.
            .or_else(|| {
                rest.parse::<u32>()
                    .ok()
                    .map(|number| format!("FU-{number}"))
            })
    };
    match action.to_ascii_lowercase().as_str() {
        "" | "list" | "ls" => Some(Asked::List),
        "add" | "new" if !rest.is_empty() => Some(Asked::Add(rest.to_owned())),
        "done" | "complete" => one().map(|key| Asked::Mark(key, FollowUpStatus::Done)),
        "dismiss" => one().map(|key| Asked::Mark(key, FollowUpStatus::Dismissed)),
        "start" => one().map(Asked::Start),
        _ => None,
    }
}

/// The message a chat about `item` opens with, for the person to send.
pub(crate) fn opening(item: &FollowUp) -> String {
    let mut text = format!("{} ({})", item.title, item.key);
    if !item.notes.is_empty() {
        text.push_str("\n\n");
        text.push_str(&item.notes);
    }
    text
}

fn rows(items: &[FollowUp]) -> Vec<OptionEntry> {
    items
        .iter()
        .map(|item| OptionEntry {
            label: crate::view::span::single_line(&format!("{}  {}", item.key, item.title), 80),
            description: item
                .notes
                .lines()
                .find(|line| !line.trim().is_empty())
                .map(|line| crate::view::span::single_line(line.trim(), 80))
                .unwrap_or_default(),
            value: item.key.clone(),
        })
        .collect()
}

impl App {
    pub(crate) async fn follow_ups_command(
        &mut self,
        arguments: &str,
        client: &ApiClient,
    ) -> Result<()> {
        let Some(asked) = parse(arguments) else {
            self.refuse_command(USAGE);
            return Ok(());
        };
        let done = match asked {
            Asked::List => self.open_follow_ups(client).await,
            Asked::Add(title) => self.note_follow_up(title, client).await,
            Asked::Mark(key, status) => self.mark_follow_up(&key, status, client).await,
            Asked::Start(key) => self.start_follow_up(&key, client).await,
        };
        if let Err(error) = done {
            // A server from before follow-ups has no such address, and says
            // nothing about it; one that has them names what is missing.
            let unknown = refusal_status(&error) == Some(reqwest::StatusCode::NOT_FOUND)
                && error.to_string() == GONE;
            self.refuse_command(if unknown {
                "This server has no follow-ups yet — update and restart it".to_owned()
            } else {
                format!("Follow-ups: {error}")
            });
        }
        Ok(())
    }

    async fn open_follow_ups(&mut self, client: &ApiClient) -> Result<()> {
        let items = client.follow_ups(FollowUpStatus::Open).await?;
        if items.is_empty() {
            self.close_overlay();
            self.notice = "No open follow-ups · /followups add <text> notes one".into();
            return Ok(());
        }
        self.open_overlay(Overlay::Options {
            title: "Follow-ups".into(),
            kind: OptionsKind::FollowUps,
            entries: rows(&items),
        });
        Ok(())
    }

    async fn note_follow_up(&mut self, title: String, client: &ApiClient) -> Result<()> {
        // The chat it is said to come from has to be one that was begun.
        let source_thread_id = (!self.is_untouched_session()).then_some(self.thread.id);
        let item = client
            .add_follow_up(&FollowUpCreateRequest {
                title,
                notes: String::new(),
                source_thread_id,
            })
            .await?;
        self.notice = format!("Noted as {} · /followups shows the list", item.key);
        Ok(())
    }

    async fn mark_follow_up(
        &mut self,
        key: &str,
        status: FollowUpStatus,
        client: &ApiClient,
    ) -> Result<()> {
        let item = client
            .update_follow_up(
                key,
                &FollowUpUpdateRequest {
                    status: Some(status),
                    ..FollowUpUpdateRequest::default()
                },
            )
            .await?;
        self.notice = match status {
            FollowUpStatus::Done => format!("{} is done", item.key),
            FollowUpStatus::Dismissed => format!("{} is dismissed", item.key),
            FollowUpStatus::Open => format!("{} is open again", item.key),
        };
        Ok(())
    }

    /// Opens a chat with the follow-up in the message box. It is sent when
    /// the person has read it over.
    async fn start_follow_up(&mut self, key: &str, client: &ApiClient) -> Result<()> {
        let items = client.follow_ups(FollowUpStatus::Open).await?;
        let Some(item) = items.into_iter().find(|item| item.key == key) else {
            self.refuse_command(format!("There is no open follow-up {key}"));
            return Ok(());
        };
        self.close_overlay();
        if !self.is_untouched_session() {
            self.open_chat_in_place(client).await?;
        }
        self.composer.set_text(opening(&item));
        self.notice = "Look it over, then press Enter to start".into();
        Ok(())
    }

    /// A follow-up was picked: what can be done with it.
    pub(crate) fn open_follow_up_actions(&mut self, key: &str) {
        let entry = |label: &str, description: &str, action: &str| OptionEntry {
            label: label.into(),
            description: description.into(),
            value: format!("{action}:{key}"),
        };
        self.open_overlay(Overlay::Options {
            title: key.to_owned(),
            kind: OptionsKind::FollowUpActions,
            entries: vec![
                entry("Start a chat", "Opens with it in the message box", "start"),
                entry("Mark done", "Takes it off the list", "done"),
                entry(
                    "Dismiss",
                    "Takes it off the list without doing it",
                    "dismiss",
                ),
            ],
        });
    }

    pub(crate) async fn follow_up_action(&mut self, value: &str, client: &ApiClient) -> Result<()> {
        let (action, key) = value.split_once(':').unwrap_or((value, ""));
        self.follow_ups_command(&format!("{action} {key}"), client)
            .await?;
        // Back to what is left, where the next one can be settled.
        if action != "start" {
            let notice = self.notice.clone();
            self.follow_ups_command("", client).await?;
            self.notice = notice;
        }
        Ok(())
    }
}
