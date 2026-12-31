//! A plan an agent presents, as the docked card holds it: how far it is
//! scrolled, which answer is picked, and what the person writes to have
//! changed. Nothing is decided until an answer goes to the server.
//!
//! The card takes keys while it has the keyboard. A letter that decides
//! something waits a moment first (see [`ANSWER_SETTLE_TIME`]): when the next
//! key shows it began a message, both go to the prompt and nothing is
//! decided.

use std::cell::RefCell;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use haarness_opentui::Line;
use haarness_protocol::{
    PLAN_REVIEW_CAPABILITY, PendingPlanReview, PlanReviewAction, PlanReviewReply,
};

use crate::elicitation::TextEntry;
use crate::input::ANSWER_SETTLE_TIME;
use crate::locale::Language;
use crate::state::{App, Overlay, ToastVariant, Waiting};
use crate::theme::Theme;

/// AltGr writes characters, and some terminals send it as these two.
const ALT_GR: KeyModifiers = KeyModifiers::CONTROL.union(KeyModifiers::ALT);

/// The answers under a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Approve,
    Clear,
    Revise,
    Dismiss,
}

impl Choice {
    pub const ALL: [Self; 4] = [Self::Approve, Self::Clear, Self::Revise, Self::Dismiss];

    pub const fn letter(self) -> char {
        match self {
            Self::Approve => 'a',
            Self::Clear => 'c',
            Self::Revise => 'r',
            Self::Dismiss => 'd',
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Approve => "Approve & build",
            Self::Clear => "Approve & clear",
            Self::Revise => "Request changes",
            Self::Dismiss => "Dismiss",
        }
    }

    fn of(letter: char) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|choice| choice.letter() == letter)
    }
}

/// The plan's text laid out for one width and theme.
struct Laid {
    width: usize,
    theme: Theme,
    lines: Vec<Line>,
}

/// A plan as far as the person got with it.
#[derive(Default)]
pub struct Draft {
    /// What to change, kept when its field closes.
    pub feedback: TextEntry,
    /// The field for it is open, and has the keys.
    pub writing: bool,
    /// The first row of the plan on screen.
    pub scroll: usize,
    /// The answer Enter gives, by its place.
    pub at: usize,
    /// The letter waiting to be sent, and when it was typed.
    settling: Option<(Choice, Instant)>,
    laid: RefCell<Option<Laid>>,
}

/// What a key on the card asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The card did all there was to do.
    Done,
    Send(PlanReviewReply),
    /// The person writes a message: the key goes to the prompt.
    Type,
}

impl Draft {
    pub fn choice(&self) -> Choice {
        Choice::ALL[self.at.min(Choice::ALL.len() - 1)]
    }

    /// The plan's lines for `width`, laid out once and kept until the width
    /// or the theme changes.
    pub(crate) fn lines<T>(
        &self,
        width: usize,
        theme: &Theme,
        lay_out: impl FnOnce() -> Vec<Line>,
        read: impl FnOnce(&[Line]) -> T,
    ) -> T {
        let mut laid = self.laid.borrow_mut();
        if !laid
            .as_ref()
            .is_some_and(|laid| laid.width == width && laid.theme == *theme)
        {
            *laid = Some(Laid {
                width,
                theme: *theme,
                lines: lay_out(),
            });
        }
        read(laid.as_ref().map_or(&[], |laid| &laid.lines))
    }

    pub(crate) fn press(&mut self, choice: Choice) -> Step {
        self.settling = None;
        self.at = Choice::ALL
            .iter()
            .position(|known| *known == choice)
            .unwrap_or(0);
        match choice {
            Choice::Approve => Step::Send(PlanReviewReply::Approve),
            Choice::Clear => Step::Send(PlanReviewReply::ApproveClear),
            Choice::Dismiss => Step::Send(PlanReviewReply::Dismiss),
            Choice::Revise => {
                self.writing = true;
                Step::Done
            }
        }
    }

    /// A key while what to change is written.
    fn write(&mut self, key: KeyEvent) -> Step {
        match key.code {
            KeyCode::Esc => self.writing = false,
            KeyCode::Enter if key.modifiers.is_empty() => {
                let feedback = self.feedback.text().trim();
                if !feedback.is_empty() {
                    return Step::Send(PlanReviewReply::Revise {
                        feedback: feedback.to_owned(),
                    });
                }
            }
            KeyCode::Enter => self.feedback.insert("\n"),
            KeyCode::Char(character)
                if KeyModifiers::SHIFT.contains(key.modifiers)
                    || key.modifiers.contains(ALT_GR) =>
            {
                self.feedback.insert(character.encode_utf8(&mut [0; 4]));
            }
            _ => {
                self.feedback.edit(key);
            }
        }
        Step::Done
    }

    /// A key typed at `typed` while the card has the keyboard. `rows` is how
    /// many rows of the plan show, `last` the furthest it scrolls.
    fn key(&mut self, key: KeyEvent, typed: Instant, rows: usize, last: usize) -> Step {
        if self.writing {
            return self.write(key);
        }
        let plain = KeyModifiers::SHIFT.contains(key.modifiers);
        let settling = self.settling.take().map(|(choice, _)| choice);
        let page = rows.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Char(letter) if plain && letter != ' ' => {
                let choice = Choice::of(letter).filter(|_| key.modifiers.is_empty());
                match (settling, choice) {
                    // The same letter again, or a letter that opens a field.
                    (Some(first), Some(choice)) if first == choice => return self.press(choice),
                    (None, Some(Choice::Revise)) => return self.press(Choice::Revise),
                    (None, Some(choice)) => {
                        self.at = Choice::ALL
                            .iter()
                            .position(|known| *known == choice)
                            .unwrap_or(0);
                        self.settling = Some((choice, typed));
                    }
                    _ => {
                        // Two letters are a word: the first is part of it.
                        self.settling = settling.map(|choice| (choice, typed));
                        return Step::Type;
                    }
                }
            }
            KeyCode::Enter if plain => return self.press(settling.unwrap_or(self.choice())),
            KeyCode::Left if plain => self.at = self.at.saturating_sub(1),
            KeyCode::BackTab => self.at = self.at.saturating_sub(1),
            KeyCode::Right | KeyCode::Tab if plain => {
                self.at = (self.at + 1).min(Choice::ALL.len() - 1);
            }
            KeyCode::Up if plain => self.scroll = self.scroll.min(last).saturating_sub(1),
            KeyCode::Down if plain => self.scroll = (self.scroll + 1).min(last),
            KeyCode::PageUp => self.scroll = self.scroll.min(last).saturating_sub(page),
            KeyCode::PageDown | KeyCode::Char(' ') if plain => {
                self.scroll = (self.scroll + page).min(last);
            }
            KeyCode::Home => self.scroll = 0,
            KeyCode::End => self.scroll = last,
            _ => {}
        }
        Step::Done
    }
}

/// What a decision came to, for a notice and for the plan's row in the chat.
pub fn decision_text(
    action: PlanReviewAction,
    switched_to: Option<&str>,
    language: Language,
) -> String {
    match (action, switched_to) {
        (PlanReviewAction::Approve, Some(agent)) => {
            language.format("Approved · Switched to {agent}", &[("agent", agent)])
        }
        (PlanReviewAction::Approve, None) => language.text("Approved").to_owned(),
        (PlanReviewAction::ApproveClear, _) => {
            language.text("Approved with fresh context").to_owned()
        }
        (PlanReviewAction::Revise, _) => language.text("Changes requested").to_owned(),
        (PlanReviewAction::Dismiss, _) => language.text("Dismissed").to_owned(),
        (PlanReviewAction::Cancel, _) => language.text("interrupted").to_owned(),
    }
}

impl App {
    /// The plan on the card, with how far the person got.
    pub fn plan_card(&self) -> Option<(&PendingPlanReview, &Draft)> {
        let plan = self.pending_plans.first()?;
        // What else asks for the person comes first, except over a plan
        // being read or answered.
        let others = !self.pending_permissions.is_empty() || !self.pending_elicitations.is_empty();
        if others && !self.plan_focus {
            return None;
        }
        Some((plan, self.plan_drafts.get(&plan.id)?))
    }

    /// Whether this client may decide: a published chat's guests read a plan
    /// and leave the decision to its owner.
    pub fn may_decide_plans(&self) -> bool {
        self.server_info.as_ref().is_none_or(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == PLAN_REVIEW_CAPABILITY)
        })
    }

    /// Whether keys and pastes go to the card.
    pub fn plan_owns_keys(&self) -> bool {
        self.plan_focus && !self.pending_plans.is_empty()
    }

    /// Whether what to change is being written.
    pub fn plan_writing(&self) -> bool {
        self.plan_owns_keys() && self.plan_card().is_some_and(|(_, draft)| draft.writing)
    }

    /// Whether a docked card other than an approval has the keyboard.
    pub fn form_owns_keys(&self) -> bool {
        self.elicitation_owns_keys() || self.plan_owns_keys()
    }

    fn plan_title(&self, plan: &PendingPlanReview) -> String {
        self.language.format(
            "Plan to review: {title}",
            &[("title", &crate::escapes::spelled_out(&plan.title))],
        )
    }

    /// The status line while the card waits.
    fn plan_notice(&mut self) {
        if let Some(plan) = self.pending_plans.first() {
            let title = self.plan_title(plan);
            self.notice = if self.plan_focus {
                title
            } else {
                format!("{title} · {}", self.language.text("ctrl+g to answer"))
            };
        }
    }

    /// Gives the card the keyboard when nothing else has or wants it.
    pub(crate) fn offer_plan_keys(&mut self) {
        if self.pending_plans.is_empty() {
            self.plan_focus = false;
        } else if !self.plan_focus
            && self.pending_permissions.is_empty()
            && self.pending_questions.is_empty()
            && self.pending_elicitations.is_empty()
        {
            self.plan_focus = self.composer.is_empty() && !self.permission_focus;
            self.plan_notice();
        }
    }

    /// Ctrl+G and a click on the card. False when no plan waits.
    pub(crate) fn focus_plan(&mut self) -> bool {
        if self.pending_plans.is_empty() {
            return false;
        }
        self.permission_focus = false;
        self.elicitation_focus = false;
        self.plan_focus = true;
        self.plan_notice();
        true
    }

    /// The keyboard goes back to the prompt, or to an approval that waited;
    /// what is written stays.
    pub(crate) fn release_plan(&mut self) {
        if let Some((_, draft)) = self.plan_mut() {
            draft.settling = None;
        }
        self.plan_focus = false;
        if self.pending_permissions.is_empty() {
            self.plan_notice();
        } else {
            self.update_permission_notice();
        }
    }

    /// A plan that arrived live.
    pub(crate) fn plan_requested(&mut self, plan: PendingPlanReview) {
        if self.pending_plans.iter().any(|known| known.id == plan.id) {
            return;
        }
        let message = self.plan_title(&plan);
        self.plan_drafts.entry(plan.id.clone()).or_default();
        self.pending_plans.push(plan);
        self.offer_plan_keys();
        self.pending_notification = Some(message.clone());
        // Drawn only where the card itself is hidden.
        self.show_toast(
            None,
            message,
            ToastVariant::Warning,
            std::time::Duration::from_secs(8),
        );
        if let Some(toast) = &mut self.notification_toast {
            toast.plan = true;
        }
    }

    /// Every plan the server says waits. What is written about one that still
    /// waits is kept.
    pub fn hydrate_plans(&mut self, plans: Vec<PendingPlanReview>) {
        self.hydrate_waiting(
            Waiting::Plan,
            plans
                .iter()
                .map(|plan| (plan.id.clone(), plan.thread_id, plan.root_thread_id)),
        );
        self.plan_drafts
            .retain(|id, _| plans.iter().any(|plan| plan.id == *id));
        let head = self.pending_plans.first().map(|plan| plan.id.clone());
        self.pending_plans = plans
            .into_iter()
            .filter(|plan| {
                plan.root_thread_id == Some(self.root_thread_id) || plan.thread_id == self.thread.id
            })
            .collect();
        for plan in &self.pending_plans {
            self.plan_drafts.entry(plan.id.clone()).or_default();
        }
        if self.pending_plans.first().map(|plan| &plan.id) != head.as_ref() {
            self.plan_focus = false;
        }
    }

    /// Takes a plan off the card once it is decided, here or elsewhere, or
    /// its turn stopped.
    pub(crate) fn plan_closed(&mut self, id: &str, notice: Option<String>) {
        self.waiting.remove(id);
        self.plan_drafts.remove(id);
        let Some(at) = self.pending_plans.iter().position(|plan| plan.id == id) else {
            return;
        };
        let plan = self.pending_plans.remove(at);
        let title = self.plan_title(&plan);
        self.dismiss_notification(&title);
        if at > 0 {
            return;
        }
        if let Some(notice) = notice {
            self.notice = notice;
        }
        if self.pending_plans.is_empty() {
            self.plan_focus = false;
            if !self.pending_permissions.is_empty() {
                self.permission_focus = self.composer.is_empty();
                self.update_permission_notice();
            } else if !self.pending_elicitations.is_empty() {
                self.offer_elicitation_keys();
            }
        }
    }

    pub(crate) fn plan_mut(&mut self) -> Option<(&PendingPlanReview, &mut Draft)> {
        let plan = self.pending_plans.first()?;
        Some((plan, self.plan_drafts.get_mut(&plan.id)?))
    }

    /// A paste while the card has the keyboard: into what is to change, or
    /// else to the prompt. False when it is for the prompt.
    pub(crate) fn paste_into_plan(&mut self, text: &str) -> bool {
        if !self.plan_owns_keys() || !matches!(self.overlay, Overlay::None) {
            return false;
        }
        if !self.plan_writing() {
            self.release_plan();
            return false;
        }
        let clean: String = text
            .trim_end_matches(['\r', '\n'])
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|character| matches!(character, '\n' | '\t') || !character.is_control())
            .collect();
        if let Some((_, draft)) = self.plan_mut() {
            draft.feedback.insert(&clean);
        }
        true
    }

    /// A key typed at `typed` while the card has the keyboard.
    pub(crate) fn plan_key(&mut self, key: KeyEvent, typed: Instant) -> Step {
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('g')
            || key.code == KeyCode::Esc && self.plan_at_rest()
        {
            self.release_plan();
            return Step::Done;
        }
        let may_decide = self.may_decide_plans();
        let (rows, last) = self.plan_rows.get();
        let Some((_, draft)) = self.plan_mut() else {
            return Step::Done;
        };
        let answers = matches!(key.code, KeyCode::Enter)
            || matches!(key.code, KeyCode::Char(letter) if Choice::of(letter).is_some());
        if answers && !may_decide {
            return Step::Done;
        }
        let step = draft.key(key, typed, rows, last);
        if step == Step::Type {
            let first = draft.settling.take().map(|(choice, _)| choice.letter());
            self.release_plan();
            if let Some(first) = first {
                self.composer.insert_char(first);
            }
        }
        step
    }

    /// Nothing is being written and no letter waits: Escape has nothing on
    /// the card to take back, and gives the keyboard to the prompt.
    fn plan_at_rest(&self) -> bool {
        self.plan_card()
            .is_none_or(|(_, draft)| !draft.writing && draft.settling.is_none())
    }

    /// A click on an answer.
    pub(crate) fn click_plan(&mut self, choice: Choice) -> Step {
        self.focus_plan();
        self.plan_mut()
            .map_or(Step::Done, |(_, draft)| draft.press(choice))
    }

    /// The wheel over the card.
    pub(crate) fn wheel_plan(&mut self, up: bool) {
        let (_, last) = self.plan_rows.get();
        if let Some((_, draft)) = self.plan_mut() {
            draft.scroll = if up {
                draft.scroll.min(last).saturating_sub(3)
            } else {
                (draft.scroll + 3).min(last)
            };
        }
    }

    /// What a report suggests, in the prompt for the person to send: beside
    /// what is written there already.
    pub(crate) fn take_suggestion(&mut self, text: &str) {
        self.plan_focus = false;
        self.elicitation_focus = false;
        self.permission_focus = false;
        if !self.composer.is_empty() {
            self.composer.insert_str("\n");
        }
        self.composer.insert_str(text);
    }

    /// When the letter that waits is sent, for the event loop to wake then.
    pub(crate) fn plan_deadline(&self) -> Option<Instant> {
        if !self.plan_owns_keys() {
            return None;
        }
        let (_, draft) = self.plan_card()?;
        draft.settling.map(|(_, typed)| typed + ANSWER_SETTLE_TIME)
    }

    /// The answer whose moment has passed with no other key.
    pub(crate) fn settled_plan(&mut self) -> Option<PlanReviewReply> {
        if self.plan_deadline()? > Instant::now() {
            return None;
        }
        let (_, draft) = self.plan_mut()?;
        let (choice, _) = draft.settling.take()?;
        match draft.press(choice) {
            Step::Send(reply) => Some(reply),
            _ => None,
        }
    }
}
