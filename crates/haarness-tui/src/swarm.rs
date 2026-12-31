//! `/swarm`: the team this conversation works in, as a pane over the chat.
//!
//! Who is in it and what each does, the tasks, and the board, where the
//! person writes to the members. It is a view of what the server keeps: the
//! pane never waits for an answer to show it, the team's events bring it.

use std::cell::Cell;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use haarness_protocol::{
    EventEnvelope, SWARM_COMMAND, TEAM_UPDATED_EVENT, TEAMS_CAPABILITY, TeamMember, TeamSnapshot,
    TeamStatus, TeamStopRequest, TeamUpdated,
};

use crate::api::ApiClient;
use crate::input::AppAction;
use crate::input::composer::Composer;
use crate::state::{App, Overlay};

/// How long a first Ctrl+X waits for the second.
const CONFIRM_TIME: Duration = Duration::from_secs(5);
/// How long the pane waits for a stop: turns that take longer to end go on
/// ending, and the events say when they have.
const STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Swarm {
    /// The team of the open conversation.
    pub team: Option<TeamSnapshot>,
    /// The pane's message box.
    pub composer: Composer,
    /// The member the keys act on, by its place in the list.
    pub picked: usize,
    /// Rows the board is scrolled up from its latest.
    pub scroll: usize,
    pub max_scroll: Cell<usize>,
    /// Rows the board had in the last frame.
    pub page: Cell<usize>,
    /// The member a first Ctrl+X was for (the coordinator: the team).
    armed: Option<(String, Instant)>,
}

impl Swarm {
    pub fn picked(&self) -> Option<&TeamMember> {
        let members = &self.team.as_ref()?.members;
        members.get(self.picked.min(members.len().saturating_sub(1)))
    }

    /// Whether another Ctrl+X stops `name`.
    pub fn armed(&self, name: &str) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|(armed, at)| armed == name && at.elapsed() <= CONFIRM_TIME)
    }
}

impl App {
    fn has_teams(&self) -> bool {
        self.server_info.as_ref().is_some_and(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == TEAMS_CAPABILITY)
        })
    }

    /// Reads the conversation's team from the server: on opening a chat, and
    /// after events may have been missed.
    pub(crate) async fn hydrate_team(&mut self, client: &ApiClient) {
        if !self.has_teams() {
            self.swarm.team = None;
            return;
        }
        if let Ok(team) = client.team_of(self.root_thread_id).await {
            self.set_team(team);
        }
    }

    fn set_team(&mut self, team: Option<TeamSnapshot>) {
        let same = matches!((&self.swarm.team, &team), (Some(old), Some(new)) if old.team.id == new.team.id);
        if !same {
            self.swarm.picked = 0;
            self.swarm.scroll = 0;
            self.swarm.armed = None;
            self.swarm.composer.clear();
        }
        self.swarm.team = team;
    }

    /// A `team.*` event; `false` for any other.
    pub(crate) fn follow_team(&mut self, event: &EventEnvelope) -> bool {
        if !event.event_type.starts_with("team.") {
            return false;
        }
        if event.root_thread_id != Some(self.root_thread_id) {
            return true;
        }
        let took = self
            .swarm
            .team
            .as_mut()
            .is_some_and(|team| team.apply(&event.event_type, &event.payload));
        // A team this chat has just made.
        if !took
            && event.event_type == TEAM_UPDATED_EVENT
            && let Ok(said) = serde_json::from_value::<TeamUpdated>(event.payload.clone())
        {
            self.set_team(Some(TeamSnapshot::starting(said.team)));
        }
        true
    }

    /// `/swarm` without a goal, where the server has teams: shows or hides
    /// the pane. `false` when the line is not that, and goes to the server.
    pub(crate) fn toggle_swarm(&mut self, name: &str, arguments: &str) -> bool {
        if !name.eq_ignore_ascii_case(SWARM_COMMAND) || !arguments.is_empty() || !self.has_teams() {
            return false;
        }
        if self.swarm.team.is_none() {
            self.refuse_command(
                self.language
                    .text("This chat has no team · /swarm <goal> starts one")
                    .to_owned(),
            );
        } else if matches!(self.overlay, Overlay::Swarm) {
            self.close_overlay();
        } else {
            self.open_swarm();
        }
        true
    }

    /// The member whose chat is open. The coordinator's is the conversation
    /// itself, which is no member's to look at.
    pub(crate) fn swarm_member(&self) -> Option<&TeamMember> {
        let team = self.swarm.team.as_ref()?;
        team.members
            .iter()
            .find(|member| member.thread_id == self.thread.id && !member.leads())
    }

    /// What the band says on entering an agent's chat: where its keys lead.
    pub(crate) fn child_notice(&self) -> String {
        self.language
            .text(if self.swarm_member().is_some() {
                "Team member's chat — ↑ parent · enter team"
            } else {
                "Child agent view — ↑ parent · ←/→ siblings"
            })
            .to_owned()
    }

    /// Shows the team over the chat, on the member whose chat it is.
    pub(crate) fn open_swarm(&mut self) {
        let chat = self.thread.id;
        if let Some(team) = &self.swarm.team
            && let Some(here) = team.members.iter().position(|it| it.thread_id == chat)
        {
            self.swarm.picked = here;
        }
        self.swarm.scroll = 0;
        self.swarm.armed = None;
        self.open_overlay(Overlay::Swarm);
        self.notice.clear();
    }

    /// A key typed in a member's chat, which has no prompt: Enter shows the
    /// team, and a letter begins a message to that member on the board.
    pub(crate) fn write_to_member(&mut self, key: KeyEvent) {
        self.open_swarm();
        let open = |team: &TeamSnapshot| team.team.status.open();
        if key.code == KeyCode::Enter || !self.swarm.team.as_ref().is_some_and(open) {
            return;
        }
        if self.swarm.composer.is_empty() {
            self.mention_member();
        }
        crate::side_chat::edit_box(&mut self.swarm.composer, key);
    }

    /// The team in a few words for the status band: nothing once it is over.
    pub(crate) fn swarm_hint(&self) -> Option<String> {
        let team = self.swarm.team.as_ref()?;
        let language = self.language;
        let counts = team.counts();
        let mut parts = Vec::new();
        match team.team.status {
            TeamStatus::Completed | TeamStatus::Stopped => return None,
            TeamStatus::Paused => parts.push(language.text("paused").to_owned()),
            TeamStatus::Active => {
                if counts.working > 0 {
                    parts.push(
                        language
                            .format("{count} working", &[("count", &counts.working.to_string())]),
                    );
                }
                if counts.waiting > 0 {
                    parts.push(
                        language
                            .format("{count} waiting", &[("count", &counts.waiting.to_string())]),
                    );
                }
            }
        }
        if counts.tasks > 0 {
            parts.push(format!("{}/{}", counts.done, counts.tasks));
        }
        if parts.is_empty() {
            parts.push(language.text("active").to_owned());
        }
        Some(format!("/{SWARM_COMMAND} {}", parts.join(" · ")))
    }

    pub(crate) fn wheel_swarm(&mut self, up: bool) {
        self.scroll_swarm(if up { 3 } else { -3 });
    }

    fn scroll_swarm(&mut self, rows: isize) {
        let next = self.swarm.scroll.saturating_add_signed(rows);
        self.swarm.scroll = next.min(self.swarm.max_scroll.get());
    }

    pub(crate) fn paste_swarm(&mut self, text: &str) {
        self.swarm.composer.paste(text);
    }

    fn pick_member(&mut self, by: isize) {
        let members = self
            .swarm
            .team
            .as_ref()
            .map_or(0, |team| team.members.len());
        self.swarm.picked = self
            .swarm
            .picked
            .min(members.saturating_sub(1))
            .saturating_add_signed(by)
            .min(members.saturating_sub(1));
        self.swarm.armed = None;
    }

    /// Ctrl+C in the pane: clears the box first, then goes back to the chat.
    pub(crate) fn swarm_interrupt(&mut self) {
        if self.swarm.composer.is_empty() {
            self.close_overlay();
        } else {
            self.swarm.composer.clear();
        }
    }

    /// A key while the pane is open. It owns every key: its box edits, Enter
    /// posts, Esc goes back to the chat.
    pub(crate) async fn swarm_key(
        &mut self,
        key: KeyEvent,
        client: &ApiClient,
    ) -> Result<AppAction> {
        let changed = key
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL);
        let one_line = !self.swarm.composer.text().contains('\n');
        // The last row stays in view, to read on from.
        let page = self.swarm.page.get().saturating_sub(1).max(1).cast_signed();
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Enter if !changed && self.swarm.composer.text().trim().is_empty() => {
                self.open_member(client).await?;
            }
            KeyCode::Enter if !changed => self.post_to_board(client).await,
            KeyCode::Up if one_line && !changed => self.pick_member(-1),
            KeyCode::Down if one_line && !changed => self.pick_member(1),
            KeyCode::PageUp => self.scroll_swarm(page),
            KeyCode::PageDown => self.scroll_swarm(-page),
            KeyCode::Tab if !changed => self.mention_member(),
            KeyCode::Char('x' | 'X') if key.modifiers == KeyModifiers::CONTROL => {
                self.stop_member(client).await;
            }
            _ => crate::side_chat::edit_box(&mut self.swarm.composer, key),
        }
        Ok(AppAction::Continue)
    }

    async fn open_member(&mut self, client: &ApiClient) -> Result<()> {
        let Some(member) = self.swarm.picked() else {
            return Ok(());
        };
        let chat = member.thread_id;
        self.close_overlay();
        if chat == self.thread.id {
            return Ok(());
        }
        if chat == self.root_thread_id {
            let known = self.threads.iter().find(|thread| thread.id == chat);
            if let Some(root) = known.cloned() {
                self.parent_stack.clear();
                self.switch_thread(root, client).await?;
            }
            return Ok(());
        }
        self.enter_child(chat, client).await?;
        // From one member's chat to another's, the way up is the team's chat.
        self.parent_stack.truncate(1);
        Ok(())
    }

    fn mention_member(&mut self) {
        let Some(name) = self.swarm.picked().map(|member| member.name.clone()) else {
            return;
        };
        let text = self.swarm.composer.text();
        let gap = if text.is_empty() || text.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        for character in format!("{gap}@{name} ").chars() {
            self.swarm.composer.insert_char(character);
        }
    }

    async fn post_to_board(&mut self, client: &ApiClient) {
        let Some(id) = self.swarm.team.as_ref().map(|team| team.team.id) else {
            return;
        };
        let body = self.swarm.composer.expanded_text().trim().to_owned();
        match client.post_team_message(id, &body).await {
            Ok(()) => {
                self.swarm.composer.clear();
                self.swarm.scroll = 0;
                self.notice.clear();
            }
            // The message stays in the box.
            Err(error) => self.notice = format!("{error:#}"),
        }
    }

    /// Ctrl+X: stops the picked member, or on the coordinator the team, once
    /// it is pressed twice.
    async fn stop_member(&mut self, client: &ApiClient) {
        let (Some(team), Some(member)) = (&self.swarm.team, self.swarm.picked()) else {
            return;
        };
        if !team.team.status.open() {
            return;
        }
        let (id, name, whole) = (team.team.id, member.name.clone(), member.leads());
        if !self.swarm.armed(&name) {
            self.notice.clear();
            self.swarm.armed = Some((name, Instant::now()));
            return;
        }
        self.swarm.armed = None;
        let request = TeamStopRequest {
            member: (!whole).then_some(name),
            clean_worktrees: false,
        };
        // A task of its own, so that the stop is sent however long that
        // takes: only the wait for its answer ends.
        let client = client.clone();
        let sent = tokio::spawn(async move { client.stop_team(id, &request).await });
        match tokio::time::timeout(STOP_WAIT, sent).await {
            Ok(Ok(Err(error))) => self.notice = format!("{error:#}"),
            Ok(Err(error)) => self.notice = error.to_string(),
            Ok(Ok(Ok(()))) | Err(_) => self.notice.clear(),
        }
    }
}
