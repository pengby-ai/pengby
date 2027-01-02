//! Steering the agent has not read yet: it waits above the prompt until the
//! next step takes it in, and until then it can be edited, moved to the queue
//! or taken back.

use crate::{
    api::{ApiClient, refusal_status},
    input_queue::{ALREADY_GONE, CHANGED_ELSEWHERE, queued_label},
    state::{App, OptionEntry, OptionsKind, Overlay, WaitingMessage},
};
use anyhow::{Result, bail};
use haarness_protocol::{Item, ItemData, ItemId};

/// Why a save was refused, in the words the editing line shows.
const ALREADY_READ: &str = "Already read by the agent · Esc or click restores your draft";

/// One steering message the agent has not read.
pub(crate) struct Steer<'a> {
    pub id: ItemId,
    pub text: &'a str,
    pub attachments: &'a [String],
}

impl App {
    /// What the running turn has been steered with and not read, oldest first.
    pub(crate) fn steers(&self) -> Vec<Steer<'_>> {
        self.pending_follow_ups()
            .into_iter()
            .filter_map(|item| match &item.data {
                ItemData::UserMessage {
                    text, attachments, ..
                } => Some(Steer {
                    id: item.id,
                    text,
                    attachments,
                }),
                _ => None,
            })
            .collect()
    }

    /// Whether steering can be changed in this chat: not on a server that
    /// keeps it as sent, nor where an external engine answers, which is handed
    /// each message as it comes.
    pub(crate) fn steers_change_here(&self) -> bool {
        crate::engines::engine_of(&self.thread).is_none()
            && self.server_info.as_ref().is_some_and(|info| {
                info.capabilities
                    .iter()
                    .any(|capability| capability == haarness_protocol::STEER_EDIT_CAPABILITY)
            })
    }

    /// What can be done to one steering message: the same menu whether it was
    /// reached from its row in the strip or from the `/queue` list.
    pub fn open_steer_actions(&mut self, id: ItemId, listed: bool) -> Result<()> {
        let Some(title) = self
            .steers()
            .into_iter()
            .find(|steer| steer.id == id)
            .map(|steer| format!("Steering: {}", queued_label(steer.text)))
        else {
            bail!("This message was already read by the agent");
        };
        if !self.steers_change_here() {
            bail!("This message was already sent and cannot be changed here");
        }
        let mut entries = Vec::new();
        // A subagent's chat is looked into, not typed in, and has no queue.
        if !self.is_child_view() {
            entries.push((
                "edit",
                "Edit",
                "load it into the prompt; Enter saves your changes",
            ));
        }
        if !self.thread.is_subagent {
            entries.push((
                "queue",
                "Move to the queue",
                "wait until the current work finishes",
            ));
        }
        entries.push(("remove", "Remove", "discard it before the agent reads it"));
        self.steer_menu = Some(id);
        self.input_queue_listed = listed;
        self.open_overlay(Overlay::Options {
            title,
            kind: OptionsKind::SteerActions,
            entries: entries
                .into_iter()
                .map(|(value, label, description)| OptionEntry {
                    label: label.into(),
                    description: description.into(),
                    value: value.into(),
                })
                .collect(),
        });
        Ok(())
    }

    pub async fn steer_action(&mut self, value: &str, client: &ApiClient) -> Result<()> {
        let id = self
            .steer_menu
            .ok_or_else(|| anyhow::anyhow!("Choose a pending message first"))?;
        let done = match value {
            "edit" => return self.edit_steer(id),
            "queue" => client
                .defer_steered_input(self.thread.id, id)
                .await
                .map(|moved| {
                    if moved.queue.revision >= self.input_queue.revision {
                        self.input_queue = moved.queue;
                    }
                    "Moved to the queue · runs after the current work"
                }),
            "remove" => client
                .remove_steered_input(self.thread.id, id)
                .await
                .map(|_| "Removed before the agent read it"),
            _ => bail!("Unknown steering action"),
        };
        let said = match done {
            Ok(said) => said,
            Err(error) => {
                // What the chat holds now says where the message went.
                self.refresh_needed = true;
                return Err(error);
            }
        };
        self.drop_item(id);
        // A message that left can no longer be saved, so an edit of it ends
        // here and the set-aside draft comes back.
        if self.is_editing(WaitingMessage::Steer(id)) {
            self.cancel_queue_edit();
        }
        if self.input_queue_listed
            && !(self.input_queue.items.is_empty() && self.pending_follow_ups().is_empty())
        {
            self.show_input_queue();
        } else {
            self.close_overlay();
        }
        self.notice = said.into();
        Ok(())
    }

    pub(crate) fn edit_steer(&mut self, id: ItemId) -> Result<()> {
        let Some(original) = self
            .steers()
            .into_iter()
            .find(|steer| steer.id == id)
            .map(|steer| (steer.text.to_owned(), steer.attachments.to_vec()))
        else {
            bail!("This message was already read by the agent");
        };
        self.edit_waiting(WaitingMessage::Steer(id), original);
        Ok(())
    }

    /// Why the steering being edited can no longer be saved.
    pub(crate) fn steer_refusal(&self, id: ItemId) -> Option<&'static str> {
        if let Some(steer) = self.steers().into_iter().find(|steer| steer.id == id) {
            let (text, attachments) = &self.queue_edit.as_ref()?.original;
            return (steer.text != text || steer.attachments != attachments)
                .then_some(CHANGED_ELSEWHERE);
        }
        let read = self
            .items
            .iter()
            .any(|item| matches!(item.data, ItemData::QueueConsumed { item_id } if item_id == id));
        Some(if read { ALREADY_READ } else { ALREADY_GONE })
    }

    /// Enter while steering is being edited: the agent reads the new words at
    /// its next step. A refusal leaves them in the prompt.
    pub(crate) async fn save_steer_edit(
        &mut self,
        id: ItemId,
        text: String,
        empty: bool,
        client: &ApiClient,
    ) -> Result<()> {
        if text.trim_start().starts_with('/') {
            self.notice = "A command cannot steer. Cancel the edit to run it.".into();
            return Ok(());
        }
        if empty {
            self.notice = "Steering needs text or an attachment · Remove discards it".into();
            return Ok(());
        }
        if let Some(reason) = self.steer_refusal(id) {
            self.refuse_edit(reason);
            return Ok(());
        }
        match client
            .edit_steered_input(self.thread.id, id, text, self.attachments.clone())
            .await
        {
            Ok(edited) => {
                self.put_item(edited);
                self.cancel_queue_edit();
                self.notice = "Steering message saved".into();
                Ok(())
            }
            Err(error) if refusal_status(&error) == Some(reqwest::StatusCode::CONFLICT) => {
                let read = error.to_string().contains("already read");
                self.refuse_edit(if read { ALREADY_READ } else { ALREADY_GONE });
                self.refresh_needed = true;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Shows an item of the open chat as the server now has it.
    pub(crate) fn put_item(&mut self, item: Item) {
        self.block_heights.borrow_mut().forget(item.id);
        match self.items.iter_mut().find(|known| known.id == item.id) {
            Some(known) => *known = item,
            None => {
                self.items.push(item);
                self.items.sort_by_key(|known| known.sequence);
            }
        }
        self.refresh_open_messages();
    }

    /// Forgets an item the server deleted from the open chat.
    pub(crate) fn drop_item(&mut self, id: ItemId) {
        self.items.retain(|item| item.id != id);
        self.refresh_open_messages();
    }
}
