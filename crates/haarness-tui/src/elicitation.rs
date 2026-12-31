//! What MCP servers ask the person, as the docked card holds it: one request
//! at a time, what is filled in so far, where the keyboard is in it and what
//! is wrong with a value. Nothing typed here leaves the card until it is
//! submitted, and then only the server that asked gets it.
//!
//! The card takes keys while it has the keyboard, and only Submit sends a
//! form: Enter in a text field goes on to the next one. A paste, however the
//! terminal hands it over, goes whole into the field the keyboard is in.

use std::collections::{BTreeMap, BTreeSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use haarness_protocol::{
    ElicitationField, ElicitationInput, ElicitationKind, ElicitationProblem, ElicitationReply,
    PendingElicitationInfo,
};
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::locale::Language;
use crate::state::{App, Overlay, ToastVariant, Waiting};

/// AltGr writes characters, and some terminals send it as these two.
const ALT_GR: KeyModifiers = KeyModifiers::CONTROL.union(KeyModifiers::ALT);

/// Text being written, and the byte its cursor is before.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TextEntry {
    text: String,
    cursor: usize,
}

impl TextEntry {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// A key that moves the cursor or takes text away. True when it took any.
    pub(crate) fn edit(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let plain = KeyModifiers::SHIFT.contains(key.modifiers);
        let end = self.text.len();
        let word = key.code == KeyCode::Backspace && !key.modifiers.is_empty()
            || control && key.code == KeyCode::Char('w');
        let cut = match key.code {
            KeyCode::Left if plain => {
                self.cursor = self.before();
                return false;
            }
            KeyCode::Right if plain => {
                self.cursor = self.after();
                return false;
            }
            KeyCode::Home => {
                self.cursor = 0;
                return false;
            }
            KeyCode::Char('a') if control => {
                self.cursor = 0;
                return false;
            }
            KeyCode::End => {
                self.cursor = end;
                return false;
            }
            KeyCode::Char('e') if control => {
                self.cursor = end;
                return false;
            }
            _ if word => self.word_before()..self.cursor,
            KeyCode::Backspace => self.before()..self.cursor,
            KeyCode::Delete => self.cursor..self.after(),
            KeyCode::Char('u') if control => 0..self.cursor,
            KeyCode::Char('k') if control => self.cursor..end,
            _ => return false,
        };
        if cut.is_empty() {
            return false;
        }
        self.remove(cut.start, cut.end);
        true
    }

    fn before(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    fn after(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |next| self.cursor + next.len())
    }

    /// Where the word before the cursor starts.
    fn word_before(&self) -> usize {
        self.text[..self.cursor]
            .trim_end()
            .rfind(char::is_whitespace)
            .map_or(0, |space| {
                space + self.text[space..].chars().next().map_or(0, char::len_utf8)
            })
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.cursor = from;
    }
}

/// What one field of the form holds.
#[derive(Clone, PartialEq, Eq)]
pub enum Entry {
    /// Text, a number, or the person's own list, as written.
    Text(TextEntry),
    Toggle(bool),
    /// The option picked, by its place.
    Choice(Option<usize>),
    Choices(BTreeSet<usize>),
}

/// The answers under the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Open the page.
    Open,
    /// Submit the form, or go on after the page.
    Accept,
    Decline,
    Cancel,
}

/// A place the keyboard can be in the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Field(usize),
    /// One option of a field that takes several, each with its own box.
    Pick(usize, usize),
    Answer(Answer),
}

impl Stop {
    pub const fn field(self) -> Option<usize> {
        match self {
            Self::Field(field) | Self::Pick(field, _) => Some(field),
            Self::Answer(_) => None,
        }
    }
}

/// A request as far as the person got with it.
#[derive(Clone)]
pub struct Draft {
    pub entries: Vec<Entry>,
    pub stops: Vec<Stop>,
    /// Which of `stops` the keyboard is in.
    pub at: usize,
    pub problems: BTreeMap<usize, ElicitationProblem>,
    /// Hidden values show while the person looks.
    pub revealed: bool,
    /// The browser was asked to open the page, and whether it did.
    pub opened: Option<bool>,
    /// Escape was pressed over filled in values: the next one drops them.
    pub leaving: bool,
    /// Rows scrolled by hand; otherwise the card follows the keyboard.
    pub scroll: Option<usize>,
    edited: bool,
}

/// What a key in the card asks of the app.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// The card did all there was to do.
    Done,
    Send(ElicitationReply),
    /// Open the page in the browser.
    Open,
    /// The person writes a message: the keyboard and the key go to the
    /// prompt.
    Type,
}

impl Draft {
    pub fn new(request: &ElicitationKind) -> Self {
        let mut stops = Vec::new();
        let mut entries = Vec::new();
        match request {
            ElicitationKind::Form { fields } => {
                for (index, field) in fields.iter().enumerate() {
                    entries.push(entry(&field.input));
                    match &field.input {
                        ElicitationInput::Choices { options, .. } if !options.is_empty() => {
                            stops.extend((0..options.len()).map(|pick| Stop::Pick(index, pick)));
                        }
                        _ => stops.push(Stop::Field(index)),
                    }
                }
            }
            ElicitationKind::Url { .. } => stops.push(Stop::Answer(Answer::Open)),
        }
        stops.extend([Answer::Accept, Answer::Decline, Answer::Cancel].map(Stop::Answer));
        Self {
            entries,
            stops,
            at: 0,
            problems: BTreeMap::new(),
            revealed: false,
            opened: None,
            leaving: false,
            scroll: None,
            edited: false,
        }
    }

    pub fn stop(&self) -> Stop {
        self.stops[self.at.min(self.stops.len() - 1)]
    }

    fn text_mut(&mut self) -> Option<&mut TextEntry> {
        match self.stop() {
            Stop::Field(field) => match self.entries.get_mut(field)? {
                Entry::Text(text) => Some(text),
                _ => None,
            },
            _ => None,
        }
    }

    /// Marks the field the keyboard is in as changed: what was wrong with it
    /// is looked at again when it is left.
    fn changed(&mut self) {
        self.edited = true;
        if let Some(field) = self.stop().field() {
            self.problems.remove(&field);
        }
    }

    pub(crate) fn go(&mut self, to: usize, fields: &[ElicitationField]) {
        let to = to.min(self.stops.len() - 1);
        let left = self.stop().field();
        self.at = to;
        self.scroll = None;
        self.revealed &= self.stop().field() == left;
        // A field left with a value says at once what is wrong with it; one
        // still blank waits for Submit.
        if let Some(index) = left.filter(|left| self.stop().field() != Some(*left))
            && let Some(field) = fields.get(index)
        {
            let value = value(field, &self.entries[index]);
            match field.checked(value.as_ref()) {
                Err(problem) if problem != ElicitationProblem::Missing => {
                    self.problems.insert(index, problem);
                }
                _ => {
                    self.problems.remove(&index);
                }
            }
        }
    }

    /// The next (or, `back`, the previous) stop, staying at either end.
    fn step(&mut self, back: bool, fields: &[ElicitationField]) {
        let to = if back {
            self.at.saturating_sub(1)
        } else {
            self.at + 1
        };
        self.go(to, fields);
    }

    /// The first stop of the next (or previous) field, or the answer beside.
    fn jump(&mut self, back: bool, fields: &[ElicitationField]) {
        let here = self.stop();
        let same = |stop: Stop| here.field().is_some() && stop.field() == here.field();
        let to = if back {
            let before = (0..self.at).rev().find(|at| !same(self.stops[*at]));
            before.map(|at| {
                let field = self.stops[at].field();
                (0..=at)
                    .rev()
                    .take_while(|at| field.is_some() && self.stops[*at].field() == field)
                    .last()
                    .unwrap_or(at)
            })
        } else {
            (self.at + 1..self.stops.len()).find(|at| !same(self.stops[*at]))
        };
        self.go(to.unwrap_or(self.at), fields);
    }

    /// Flips the box or moves to the next option where the keyboard is.
    fn change(&mut self, back: bool, fields: &[ElicitationField]) {
        let stop = self.stop();
        let Some(index) = stop.field() else {
            return;
        };
        let Some(field) = fields.get(index) else {
            return;
        };
        match (&mut self.entries[index], stop) {
            (Entry::Toggle(on), _) => *on = !*on,
            (Entry::Choices(picked), Stop::Pick(_, pick)) => {
                if !picked.remove(&pick) {
                    picked.insert(pick);
                }
            }
            (Entry::Choice(picked), _) => {
                let ElicitationInput::Choice { options, .. } = &field.input else {
                    return;
                };
                *picked = next_choice(*picked, options.len(), back, field.required);
            }
            _ => return,
        }
        self.changed();
    }

    /// The form's values, or `None` with every problem noted and the keyboard
    /// in the first field that has one.
    fn content(&mut self, fields: &[ElicitationField]) -> Option<BTreeMap<String, Value>> {
        let mut content = BTreeMap::new();
        self.problems.clear();
        for (index, field) in fields.iter().enumerate() {
            match field.checked(value(field, &self.entries[index]).as_ref()) {
                Ok(Some(value)) => {
                    content.insert(field.name.clone(), value);
                }
                Ok(None) => {}
                Err(problem) => {
                    self.problems.insert(index, problem);
                }
            }
        }
        let Some((first, _)) = self.problems.first_key_value() else {
            return Some(content);
        };
        let first = *first;
        self.at = self
            .stops
            .iter()
            .position(|stop| stop.field() == Some(first))
            .unwrap_or(self.at);
        self.scroll = None;
        None
    }

    fn answer(&mut self, answer: Answer, fields: &[ElicitationField]) -> Outcome {
        match answer {
            Answer::Open => Outcome::Open,
            Answer::Accept => self.content(fields).map_or(Outcome::Done, |content| {
                Outcome::Send(ElicitationReply::Accept { content })
            }),
            Answer::Decline => Outcome::Send(ElicitationReply::Decline),
            Answer::Cancel if self.edited && !self.leaving => {
                self.leaving = true;
                Outcome::Done
            }
            Answer::Cancel => Outcome::Send(ElicitationReply::Cancel),
        }
    }

    /// What Enter or a click does where the keyboard is.
    pub(crate) fn press(&mut self, fields: &[ElicitationField]) -> Outcome {
        match self.stop() {
            Stop::Answer(answer) => return self.answer(answer, fields),
            Stop::Field(field) if matches!(self.entries[field], Entry::Text(_)) => {
                self.jump(false, fields);
            }
            _ => self.change(false, fields),
        }
        Outcome::Done
    }

    fn key(&mut self, key: KeyEvent, fields: &[ElicitationField]) -> Outcome {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let plain = KeyModifiers::SHIFT.contains(key.modifiers);
        if key.code != KeyCode::Esc {
            self.leaving = false;
        }
        match key.code {
            KeyCode::Esc => return self.answer(Answer::Cancel, fields),
            KeyCode::Char('s') if control => return self.answer(Answer::Accept, fields),
            KeyCode::Char('d') if control => return self.answer(Answer::Decline, fields),
            KeyCode::Tab if plain => self.jump(false, fields),
            KeyCode::BackTab => self.jump(true, fields),
            KeyCode::Up if plain => self.step(true, fields),
            KeyCode::Down if plain => self.step(false, fields),
            _ if self.text_mut().is_some() => self.write(key, fields),
            KeyCode::Enter if plain => return self.press(fields),
            KeyCode::Char(' ') if plain && self.stop().field().is_some() => {
                self.change(false, fields);
            }
            KeyCode::Left | KeyCode::Right if plain => {
                let back = key.code == KeyCode::Left;
                match self.stop() {
                    Stop::Answer(_) => {
                        // Beside the first answer is the last field, which
                        // the arrows up and down reach.
                        let first = self.stops.iter().position(|stop| stop.field().is_none());
                        if !back || Some(self.at) != first {
                            self.step(back, fields);
                        }
                    }
                    Stop::Field(field) if matches!(self.entries[field], Entry::Choice(_)) => {
                        self.change(back, fields);
                    }
                    _ => {}
                }
            }
            // With no field to write in, a letter begins a message.
            KeyCode::Char(character) if plain && character != ' ' && self.entries.is_empty() => {
                return Outcome::Type;
            }
            _ => {}
        }
        Outcome::Done
    }

    /// A key in a text field.
    fn write(&mut self, key: KeyEvent, fields: &[ElicitationField]) {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let plain = KeyModifiers::SHIFT.contains(key.modifiers);
        match key.code {
            KeyCode::Char(character) if plain || key.modifiers.contains(ALT_GR) => {
                self.insert(character.encode_utf8(&mut [0; 4]), fields);
            }
            KeyCode::Enter if key.modifiers.is_empty() => self.jump(false, fields),
            KeyCode::Enter => {
                self.insert("\n", fields);
            }
            KeyCode::Char('r') if control => {
                let secret = self
                    .stop()
                    .field()
                    .and_then(|field| fields.get(field))
                    .is_some_and(|field| field.secret);
                self.revealed = secret && !self.revealed;
            }
            _ => {
                if self.text_mut().is_some_and(|text| text.edit(key)) {
                    self.changed();
                }
            }
        }
    }

    /// Text typed or pasted into the field the keyboard is in, and into no
    /// other: its line ends and tabs never move on. False where nothing can
    /// be written.
    fn insert(&mut self, given: &str, fields: &[ElicitationField]) -> bool {
        let lines = self
            .stop()
            .field()
            .and_then(|field| fields.get(field))
            .is_some_and(|field| takes_lines(&field.input));
        let Some(text) = self.text_mut() else {
            return false;
        };
        let clean: String = given
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .map(|character| match character {
                '\n' if !lines => ' ',
                other => other,
            })
            .filter(|character| matches!(character, '\n' | '\t') || !character.is_control())
            .collect();
        text.insert(&clean);
        self.changed();
        true
    }
}

fn entry(input: &ElicitationInput) -> Entry {
    match input {
        ElicitationInput::Text { default, .. } => {
            Entry::Text(TextEntry::new(default.as_deref().unwrap_or_default()))
        }
        ElicitationInput::Number { default, .. } => Entry::Text(TextEntry::new(
            &default.map(|number| number.to_string()).unwrap_or_default(),
        )),
        ElicitationInput::Toggle { default } => Entry::Toggle(*default),
        ElicitationInput::Choice { options, default } => Entry::Choice(
            default
                .as_ref()
                .and_then(|default| options.iter().position(|option| option.value == *default)),
        ),
        ElicitationInput::Choices {
            options, default, ..
        } if options.is_empty() => Entry::Text(TextEntry::new(&default.join(", "))),
        ElicitationInput::Choices {
            options, default, ..
        } => Entry::Choices(
            (0..options.len())
                .filter(|index| default.contains(&options[*index].value))
                .collect(),
        ),
    }
}

/// Whether the field's text may run over several lines (a key pasted whole,
/// say): one that must be a date, an address or a number is one line.
const fn takes_lines(input: &ElicitationInput) -> bool {
    matches!(
        input,
        ElicitationInput::Text { format: None, .. } | ElicitationInput::Choices { .. }
    )
}

/// The option after (or before) `picked` of `count`, by way of none where the
/// field may stay empty.
fn next_choice(picked: Option<usize>, count: usize, back: bool, required: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let (end, start) = if back { (0, last) } else { (last, 0) };
    match picked {
        Some(at) if at != end => Some(if back { at - 1 } else { at + 1 }),
        Some(_) if !required => None,
        _ => Some(start),
    }
}

/// `entry` as the value the server would get, unchecked.
fn value(field: &ElicitationField, entry: &Entry) -> Option<Value> {
    match (&field.input, entry) {
        (ElicitationInput::Number { .. }, Entry::Text(text)) => {
            let text = text.text.trim();
            if text.is_empty() {
                return None;
            }
            let whole = text.parse::<i64>().ok().map(Value::from);
            let number = || {
                text.parse()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
            };
            Some(whole.or_else(number).unwrap_or_else(|| text.into()))
        }
        (ElicitationInput::Choices { .. }, Entry::Text(text)) => Some(
            text.text
                .split([',', '\n'])
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect(),
        ),
        (
            ElicitationInput::Text {
                format: Some(_), ..
            },
            Entry::Text(text),
        ) => Some(text.text.trim().into()),
        (_, Entry::Text(text)) => Some(text.text.as_str().into()),
        (_, Entry::Toggle(on)) => Some((*on).into()),
        (ElicitationInput::Choice { options, .. }, Entry::Choice(picked)) => {
            picked.map(|picked| options[picked].value.as_str().into())
        }
        (ElicitationInput::Choices { options, .. }, Entry::Choices(picked)) => Some(
            picked
                .iter()
                .map(|picked| options[*picked].value.as_str())
                .collect(),
        ),
        _ => None,
    }
}

/// What is wrong with a value, as advice.
pub fn problem_text(problem: &ElicitationProblem, language: Language) -> String {
    use ElicitationProblem as Problem;
    let count = |key: &str, count: String| language.format(key, &[("count", &count)]);
    let words = match problem {
        Problem::Missing => "Fill this in",
        Problem::NotANumber => "This needs a number",
        Problem::NotWhole => "Enter a whole number",
        Problem::Below(least) => return count("Enter {count} or more", least.to_string()),
        Problem::Above(most) => return count("Enter {count} or less", most.to_string()),
        Problem::TooShort(least) => {
            return count("Write at least {count} characters", least.to_string());
        }
        Problem::TooLong(most) => {
            return count("Write no more than {count} characters", most.to_string());
        }
        Problem::TooFew(least) => return count("Pick at least {count}", least.to_string()),
        Problem::TooMany(most) => return count("Pick no more than {count}", most.to_string()),
        Problem::NotAChoice => "Pick one of the choices",
        Problem::NotA(format) => match format.as_str() {
            "email" => "Enter a full email address",
            "uri" => "Enter a full web address",
            "date" => "Enter a date such as 2026-12-30",
            _ => "Enter a date and time such as 2026-12-30T09:00:00Z",
        },
        Problem::WrongKind | Problem::Unknown => "This value does not fit here",
    };
    language.text(words).to_owned()
}

/// The form's fields; none for a page.
pub fn fields(request: &ElicitationKind) -> &[ElicitationField] {
    match request {
        ElicitationKind::Form { fields } => fields,
        ElicitationKind::Url { .. } => &[],
    }
}

impl App {
    pub fn first_pending_elicitation(&self) -> Option<&PendingElicitationInfo> {
        self.pending_elicitations.first()
    }

    /// The request on the card, with what is filled in.
    pub fn elicitation_card(&self) -> Option<(&PendingElicitationInfo, &Draft)> {
        let asked = self.first_pending_elicitation()?;
        // An approval comes first, except over a form being filled in; and
        // so does a plan being read.
        if !self.pending_permissions.is_empty() && !self.elicitation_focus || self.plan_owns_keys()
        {
            return None;
        }
        Some((asked, self.elicitation_drafts.get(&asked.id)?))
    }

    /// Whether keys and pastes go to the card.
    pub fn elicitation_owns_keys(&self) -> bool {
        self.elicitation_focus && !self.pending_elicitations.is_empty()
    }

    pub(crate) fn elicitation_title(&self, asked: &PendingElicitationInfo) -> String {
        self.language.format(
            "{server} needs your input",
            &[("server", &asked.server_name)],
        )
    }

    /// The status line while the card waits.
    fn elicitation_notice(&mut self) {
        if let Some(asked) = self.first_pending_elicitation() {
            let title = self.elicitation_title(asked);
            self.notice = if self.elicitation_focus {
                title
            } else {
                format!("{title} · {}", self.language.text("ctrl+g to answer"))
            };
        }
    }

    /// Gives the card the keyboard when nothing else has or wants it.
    pub(crate) fn offer_elicitation_keys(&mut self) {
        if self.pending_elicitations.is_empty() {
            self.elicitation_focus = false;
        } else if !self.elicitation_focus {
            self.elicitation_focus = self.composer.is_empty()
                && !self.permission_focus
                && self.pending_permissions.is_empty()
                && self.pending_questions.is_empty()
                && !self.plan_owns_keys();
            if self.pending_permissions.is_empty() && self.pending_questions.is_empty() {
                self.elicitation_notice();
            }
        }
        self.offer_plan_keys();
    }

    /// Ctrl+G and a click on the card. False when no request waits.
    pub(crate) fn focus_elicitation(&mut self) -> bool {
        if self.pending_elicitations.is_empty() {
            return false;
        }
        self.permission_focus = false;
        self.plan_focus = false;
        self.elicitation_focus = true;
        self.elicitation_notice();
        true
    }

    /// The keyboard goes back to the prompt, or to an approval that waited;
    /// what is filled in stays.
    pub(crate) fn release_elicitation(&mut self) {
        self.elicitation_focus = false;
        if self.pending_permissions.is_empty() {
            self.elicitation_notice();
        } else {
            self.update_permission_notice();
        }
    }

    /// A request that arrived live.
    pub(crate) fn elicitation_requested(&mut self, asked: PendingElicitationInfo) {
        if self
            .pending_elicitations
            .iter()
            .any(|pending| pending.id == asked.id)
        {
            return;
        }
        let message = self.elicitation_title(&asked);
        self.elicitation_drafts
            .entry(asked.id.clone())
            .or_insert_with(|| Draft::new(&asked.request));
        // Behind those already waiting: the card never changes under a hand.
        self.pending_elicitations.push(asked);
        self.offer_elicitation_keys();
        self.pending_notification = Some(message.clone());
        // Drawn only where the card itself is hidden.
        self.show_toast(
            None,
            message,
            ToastVariant::Warning,
            std::time::Duration::from_secs(8),
        );
        if let Some(toast) = &mut self.notification_toast {
            toast.elicitation = true;
        }
    }

    /// Everything the server says waits. What is filled in for a request that
    /// still waits is kept, in chats out of view too.
    pub fn hydrate_elicitations(&mut self, asked: Vec<PendingElicitationInfo>) {
        self.hydrate_waiting(
            Waiting::Input,
            asked
                .iter()
                .map(|asked| (asked.id.clone(), asked.thread_id, asked.root_thread_id)),
        );
        self.elicitation_drafts
            .retain(|id, _| asked.iter().any(|asked| asked.id == *id));
        let head = self
            .first_pending_elicitation()
            .map(|asked| asked.id.clone());
        self.pending_elicitations = asked
            .into_iter()
            .filter(|asked| {
                asked.root_thread_id == Some(self.root_thread_id)
                    || asked.thread_id == self.thread.id
            })
            .collect();
        for asked in &self.pending_elicitations {
            self.elicitation_drafts
                .entry(asked.id.clone())
                .or_insert_with(|| Draft::new(&asked.request));
        }
        if self.first_pending_elicitation().map(|asked| &asked.id) != head.as_ref() {
            self.elicitation_focus = false;
        }
    }

    /// Takes a request off the card once it is answered, here or elsewhere,
    /// or its server stopped waiting. What was filled in goes with it.
    pub(crate) fn elicitation_closed(&mut self, id: &str, notice: Option<String>) {
        self.waiting.remove(id);
        self.elicitation_drafts.remove(id);
        let Some(at) = self
            .pending_elicitations
            .iter()
            .position(|asked| asked.id == id)
        else {
            return;
        };
        let asked = self.pending_elicitations.remove(at);
        let title = self.elicitation_title(&asked);
        self.dismiss_notification(&title);
        // The next one starts with the keyboard only where this one had it.
        if at == 0 {
            if let Some(notice) = notice {
                self.notice = notice;
            }
            if self.pending_elicitations.is_empty() {
                self.elicitation_focus = false;
                if self.pending_permissions.is_empty() {
                    self.offer_plan_keys();
                } else {
                    self.permission_focus = self.composer.is_empty();
                    self.update_permission_notice();
                }
            }
        }
    }

    /// A paste while the card has the keyboard: into the field it is in, or
    /// nowhere. False when it is for the prompt.
    pub(crate) fn paste_into_elicitation(&mut self, text: &str) -> bool {
        if !self.elicitation_owns_keys() || !matches!(self.overlay, Overlay::None) {
            return false;
        }
        let Some((asked, draft)) = self.elicitation_mut() else {
            return false;
        };
        let fields = fields(&asked.request);
        if fields.is_empty() {
            self.release_elicitation();
            return false;
        }
        draft.leaving = false;
        draft.insert(text.trim_end_matches(['\r', '\n']), fields);
        true
    }

    pub(crate) fn elicitation_mut(&mut self) -> Option<(&PendingElicitationInfo, &mut Draft)> {
        let asked = self.pending_elicitations.first()?;
        Some((asked, self.elicitation_drafts.get_mut(&asked.id)?))
    }

    /// A key while the card has the keyboard.
    pub(crate) fn elicitation_key(&mut self, key: KeyEvent) -> Outcome {
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('g') {
            self.release_elicitation();
            return Outcome::Done;
        }
        if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            let (offset, shown, total) = self.elicitation_rows.get();
            let last = total.saturating_sub(shown);
            if let Some((_, draft)) = self.elicitation_mut() {
                let page = shown.saturating_sub(1).max(1);
                draft.scroll = Some(if key.code == KeyCode::PageUp {
                    offset.saturating_sub(page)
                } else {
                    (offset + page).min(last)
                });
            }
            return Outcome::Done;
        }
        let Some((asked, draft)) = self.elicitation_mut() else {
            return Outcome::Done;
        };
        let outcome = draft.key(key, fields(&asked.request));
        if outcome == Outcome::Type {
            self.release_elicitation();
        }
        outcome
    }

    /// A click on a stop of the card.
    pub(crate) fn click_elicitation(&mut self, stop: Stop) -> Outcome {
        self.focus_elicitation();
        let Some((asked, draft)) = self.elicitation_mut() else {
            return Outcome::Done;
        };
        let fields = fields(&asked.request);
        let Some(at) = draft.stops.iter().position(|known| *known == stop) else {
            return Outcome::Done;
        };
        draft.leaving &= stop == Stop::Answer(Answer::Cancel);
        draft.go(at, fields);
        if draft.text_mut().is_some() {
            return Outcome::Done;
        }
        draft.press(fields)
    }

    /// Opens the page of the request on the card. Its address was checked
    /// when the server sent it, and `open` takes only web pages.
    pub(crate) fn open_elicitation_page(&mut self, open: impl FnOnce(&str) -> bool) {
        let Some((asked, draft)) = self.elicitation_mut() else {
            return;
        };
        let ElicitationKind::Url { url, .. } = &asked.request else {
            return;
        };
        draft.opened = Some(open(url));
        if let Some(at) = draft
            .stops
            .iter()
            .position(|stop| *stop == Stop::Answer(Answer::Accept))
            && draft.opened == Some(true)
        {
            draft.at = at;
        }
    }
}
