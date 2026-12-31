//! The team a `pengby run` leaves at work: `/swarm` answers as soon as its
//! members have started, so the run says that they go on, or with
//! `--wait-background` waits until the last of them has reported.

use anyhow::Result;
use haarness_protocol::{TeamSnapshot, TeamStatus, ThreadId};
use haarness_tui::api::ApiClient;
use serde_json::json;

pub(crate) struct Team {
    chat: ThreadId,
    snapshot: Option<TeamSnapshot>,
    /// The chat and its team were quiet the last time they were read.
    rested: bool,
}

impl Team {
    /// The team chat `chat` leads, if any.
    pub(crate) async fn of(client: &ApiClient, chat: ThreadId) -> Result<Self> {
        Ok(Self {
            chat,
            snapshot: client.team_of(chat).await?,
            rested: false,
        })
    }

    /// How many members work or wait for an approval, the coordinator apart:
    /// its turns are the chat's own.
    pub(crate) fn at_work(&self) -> usize {
        self.snapshot.as_ref().map_or(0, |team| {
            team.members
                .iter()
                .filter(|member| !member.leads() && member.status.busy())
                .count()
        })
    }

    /// Whether the team is through. A report is on its way for a moment
    /// between its member's turn and the coordinator's, so both have to be
    /// quiet twice in a row.
    pub(crate) async fn quiet(&mut self, client: &ApiClient, chat_rests: bool) -> Result<bool> {
        self.snapshot = client.team_of(self.chat).await?;
        let open = self
            .snapshot
            .as_ref()
            .is_some_and(|team| team.team.status == TeamStatus::Active);
        if !open {
            return Ok(true);
        }
        let rests = chat_rests && self.at_work() == 0;
        Ok(std::mem::replace(&mut self.rested, rests) && rests)
    }

    /// Says that the members go on without the run.
    pub(crate) fn say_detached(&self, as_json: bool) {
        let count = self.at_work();
        if count == 0 {
            return;
        }
        if as_json {
            println!(
                "{}",
                json!({"type": "team", "status": "detached", "count": count})
            );
        } else if let Some(line) = self.continues() {
            eprintln!("{line}.");
        }
    }

    /// `2 team members continue on the Pengby server`; nothing with none.
    pub(crate) fn continues(&self) -> Option<String> {
        match self.at_work() {
            0 => None,
            1 => Some("1 team member continues on the Pengby server".into()),
            count => Some(format!(
                "{count} team members continue on the Pengby server"
            )),
        }
    }
}
