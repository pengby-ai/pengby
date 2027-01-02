//! Whether a person's message asks for another agent: the one rule behind
//! every way Pengby's own agent hands work to an engine. The model's idea
//! never counts, only what the person wrote.

use haarness_protocol::{Item, ItemData, TurnId};

/// What a person's message says about an agent; a later one here counts for
/// more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wish {
    Unsaid,
    Unwanted,
    Wanted,
}

/// What the person wrote in `turn`: not what Pengby, a hook or another agent
/// put there.
#[must_use]
pub fn words_of_the_person(items: &[Item], turn: TurnId) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.turn_id == Some(turn))
        .filter_map(|item| match &item.data {
            // A command's prompt is its author's; the person typed its line.
            ItemData::UserMessage {
                text,
                synthetic: false,
                hook: None,
                command_line,
                ..
            } => Some(command_line.as_ref().unwrap_or(text)),
            _ => None,
        })
        .filter(|text| !crate::is_session_message(text) && !crate::is_turn_reminder(text))
        .cloned()
        .collect()
}

/// Names that mean other things in talk about software: a text cursor, the
/// number, a JavaScript engine, another vendor's API. Alone they count only
/// after `@`, or where the sentence asks someone for something.
const EVERYDAY: &[&str] = &[
    "copilot", "cursor", "fx", "gemini", "grok", "hermes", "kiro", "muse", "pi",
];
/// Who comes next is asked to do something.
const ASKS: &[&str] = &["ask", "asking", "have", "let", "get", "tell", "want"];
/// What comes next is used, if the sentence then goes on without a noun
/// ("use cursor pagination").
const USES: &[&str] = &["use", "using", "try", "call", "via"];
/// Words between a verb and the one it is about.
const LINKS: &[&str] = &[
    "to", "with", "by", "from", "through", "on", "and", "or", "also", "then", "both",
];
/// Verbs that hand work over, before a link.
const HANDS: &[&str] = &[
    "hand",
    "give",
    "send",
    "pass",
    "delegate",
    "assign",
    "run",
    "review",
    "reviewed",
    "check",
    "checked",
    "implement",
    "implemented",
    "do",
    "done",
    "work",
];
const AFTER_USE: &[&str] = &[
    "to", "for", "on", "with", "and", "or", "as", "instead", "please", "here", "now", "this",
    "that", "too", "again",
];
const NEGATIONS: &[&str] = &[
    "don't",
    "dont",
    "not",
    "never",
    "without",
    "no",
    "avoid",
    "except",
    "skip",
    "stop",
    "instead",
    "rather",
    "than",
    "doesn't",
    "shouldn't",
    "won't",
    "can't",
    "cannot",
    "isn't",
];

/// What `text` says about the engine called `names`.
#[must_use]
pub fn wish_for_engine(text: &str, names: &[String]) -> Wish {
    let text = plain(text);
    strongest(names.iter().flat_map(|name| {
        places(&text, name).map(|place| {
            if place.is_refused() {
                Wish::Unwanted
            } else if place.mentioned || !EVERYDAY.contains(&name.as_str()) || place.is_asked() {
                Wish::Wanted
            } else {
                Wish::Unsaid
            }
        })
    }))
}

/// What `text` says about the agent `id`, whose definition chose its name.
/// A name of one plain word needs a sentence that asks for it. One a
/// `project` brings could be any word people write ("fix", "front-end"), so
/// it counts only after `@`, or where the person speaks of the agent as one
/// ("use the reviewer agent").
#[must_use]
pub fn wish_for_agent(text: &str, id: &str, project: bool) -> Wish {
    let id = id.trim().to_lowercase();
    if id.is_empty() {
        return Wish::Unsaid;
    }
    let text = plain(text);
    // An agent picked from the `@` list is written out as this sentence.
    if text.contains(&crate::definitions::delegation_hint(&id).to_lowercase()) {
        return Wish::Wanted;
    }
    let telling = id.contains(|character: char| !character.is_alphabetic());
    strongest(
        places(&text, &id)
            // `kit:reviewer` is another agent than `kit` and `reviewer`.
            .filter(|place| !place.is_part_of_a_longer_name())
            .map(|place| {
                if place.is_refused() {
                    return Wish::Unwanted;
                }
                let asked = place.mentioned
                    || place.is_asked_as_agent()
                    || !project && (telling || place.is_asked());
                if asked { Wish::Wanted } else { Wish::Unsaid }
            }),
    )
}

fn strongest(wishes: impl Iterator<Item = Wish>) -> Wish {
    wishes.max().unwrap_or(Wish::Unsaid)
}

/// The person's own words in `text`, ready to be searched.
fn plain(text: &str) -> String {
    own_words(text).to_lowercase().replace('\u{2019}', "'")
}

/// `text` without what a person quotes or attaches: fenced code, quoted lines,
/// and the files, folders and pages a client or the server writes out as
/// `<details>` blocks. A repository's own files must not speak for the person.
/// A long paste is such a block only to save room: a task written elsewhere
/// and pasted is the person's message, as it is where a client sends it as
/// plain text, so it is read by the same rules.
fn own_words(text: &str) -> String {
    let mut fence: Option<(char, usize)> = None;
    let mut attached = false;
    let mut own = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(mut line) = lines.next() {
        let marker = fence_marker(line);
        if let Some((mark, length)) = fence {
            // A longer fence may hold shorter ones.
            if marker.is_some_and(|(other, count, rest)| {
                other == mark && count >= length && rest.trim().is_empty()
            }) {
                fence = None;
            }
            continue;
        }
        if let Some((mark, length, _)) = marker {
            fence = Some((mark, length));
            continue;
        }
        if attached {
            let Some(rest) = line.strip_prefix("</details>") else {
                continue;
            };
            attached = false;
            line = rest;
        }
        if let Some(rest) = line.strip_suffix("<details>")
            && lines
                .peek()
                .is_some_and(|next| next.starts_with("<summary>"))
        {
            attached = true;
            line = rest;
        }
        if !line.trim_start().starts_with('>') {
            own.push(line.to_owned());
        }
        if attached && lines.peek().is_some_and(|summary| is_paste(summary)) {
            own.push(own_words(&fenced(&mut lines)));
        }
    }
    own.join("\n")
}

/// The first line of `text` that says something, to name a chat by: in the
/// person's own words, or else what they attached or quoted.
pub(crate) fn opening_line(text: &str) -> Option<String> {
    let first = |text: &str| {
        text.lines()
            .map(|line| {
                let line = line.trim();
                let label = line
                    .strip_prefix("<summary>")
                    .and_then(|label| label.strip_suffix("</summary>"));
                let heading = line.trim_start_matches('#');
                match label {
                    Some(label) => label,
                    None if heading.starts_with(' ') => heading,
                    None => line,
                }
            })
            .filter(|line| *line != "<details>")
            .map(haarness_protocol::clean_chat_title)
            .find(|line| !line.is_empty())
    };
    first(&own_words(text)).or_else(|| first(text))
}

/// Whether `summary` heads a long paste a client folded (`Pasted text · 214
/// lines`). Files and folders are headed by what they are.
fn is_paste(summary: &str) -> bool {
    summary
        .strip_prefix("<summary>Pasted text · ")
        .and_then(|rest| {
            rest.strip_suffix(" lines</summary>")
                .or_else(|| rest.strip_suffix(" line</summary>"))
        })
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

/// What the next code fence in `lines` holds, read up to its end.
fn fenced<'a>(lines: &mut impl Iterator<Item = &'a str>) -> String {
    let Some((mark, length, _)) = lines.find_map(fence_marker) else {
        return String::new();
    };
    let inside = lines.take_while(|line| {
        !fence_marker(line).is_some_and(|(other, count, rest)| {
            other == mark && count >= length && rest.trim().is_empty()
        })
    });
    inside.collect::<Vec<_>>().join("\n")
}

/// The mark a code fence is made of, how many there are, and what follows.
fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let mark = line
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let rest = line.trim_start_matches(mark);
    let count = line.len() - rest.len();
    // "```like this```" is a word in code, not a fence.
    (count >= 3 && !(mark == '`' && rest.contains('`'))).then_some((mark, count, rest))
}

/// Where a name stands in a message as a word of its own.
struct Place<'a> {
    before: &'a str,
    after: &'a str,
    /// It follows `@`.
    mentioned: bool,
}

/// Every place in `text` where `name` is a word. `CLAUDE.md`, `~/.codex`,
/// `claude-work` and `src/pi` name other things.
fn places<'a>(text: &'a str, name: &str) -> impl Iterator<Item = Place<'a>> {
    let joins = |character: char| {
        character.is_alphanumeric() || matches!(character, '-' | '_' | '/' | '\\' | '.')
    };
    let length = name.len();
    text.match_indices(name)
        .map(|(at, _)| at)
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(move |at| {
            let (before, after) = (&text[..at], &text[at + length..]);
            let mention = before.strip_suffix('@');
            if mention
                .unwrap_or(before)
                .chars()
                .next_back()
                .is_some_and(joins)
            {
                return None;
            }
            let mut follows = after.chars();
            match follows.next() {
                Some('.') if !follows.next().is_some_and(char::is_alphanumeric) => {}
                // So does the address `claude@example.com`.
                Some(character) if joins(character) || character == '@' => return None,
                _ => {}
            }
            Some(Place {
                before,
                after,
                mentioned: mention.is_some(),
            })
        })
}

fn words(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric() && character != '\'')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn among(word: Option<&String>, list: &[&str]) -> bool {
    word.is_some_and(|word| list.contains(&word.as_str()))
}

const fn ends_clause(character: char) -> bool {
    matches!(character, ',' | ';' | ':' | '.' | '!' | '?' | '\n')
}

impl Place<'_> {
    /// The words before it in its clause.
    fn clause(&self) -> Vec<String> {
        words(self.before.rsplit(ends_clause).next().unwrap_or_default())
    }

    fn next_word(&self) -> Option<String> {
        words(self.after.split(ends_clause).next().unwrap_or_default())
            .into_iter()
            .next()
    }

    fn is_refused(&self) -> bool {
        let clause = self.clause();
        let near = &clause[clause.len().saturating_sub(4)..];
        near.iter().enumerate().any(|(index, word)| {
            NEGATIONS.contains(&word.as_str())
                // "Why not ask codex?" and "not only codex" want it.
                && !(word == "not"
                    && (index > 0 && near[index - 1] == "why"
                        || near.get(index + 1).is_some_and(|next| next == "only")))
        })
    }

    /// Whether the sentence asks it for something.
    fn is_asked(&self) -> bool {
        let clause = self.clause();
        let last = clause.last();
        let next = self.next_word();
        let sentence = words(
            self.before
                .rsplit(['.', ';', '!', '?', '\n'])
                .next()
                .unwrap_or_default(),
        );
        let recent = &sentence[sentence.len().saturating_sub(8)..];
        among(last, ASKS)
            || among(last, USES) && (next.is_none() || among(next.as_ref(), AFTER_USE))
            || (last.is_none() || among(last, LINKS))
                && recent.iter().any(|word| {
                    [ASKS, USES, HANDS]
                        .iter()
                        .any(|verbs| verbs.contains(&word.as_str()))
                })
    }

    /// Whether the sentence asks for it by calling it an agent: "use the
    /// reviewer agent", "have the reviewer subagent look".
    fn is_asked_as_agent(&self) -> bool {
        let clause = self.clause();
        let verb = clause
            .iter()
            .rev()
            .find(|word| !["the", "my", "our", "your"].contains(&word.as_str()));
        among(self.next_word().as_ref(), &["agent", "subagent"])
            && (among(verb, ASKS) || among(verb, USES))
    }

    fn is_part_of_a_longer_name(&self) -> bool {
        let word = |character: Option<char>| character.is_some_and(char::is_alphanumeric);
        let before = self.before.strip_suffix('@').unwrap_or(self.before);
        before
            .strip_suffix(':')
            .is_some_and(|rest| word(rest.chars().next_back()))
            || self
                .after
                .strip_prefix(':')
                .is_some_and(|rest| word(rest.chars().next()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_person_who_names_an_engine_wants_it() {
        let claude = names(&["claude-code", "claude", "claude code"]);
        let codex = names(&["codex", "openai codex"]);
        for text in [
            "@claude fix the tests",
            "@claude-code fix the tests",
            "Have Claude Code review this.",
            "ask CLAUDE to look at it",
            "What would claude say?",
            "please (claude) do it",
            "Why not ask claude?",
        ] {
            assert_eq!(wish_for_engine(text, &claude), Wish::Wanted, "{text}");
        }
        let both = "have @claude-code implement X and @codex review Y";
        assert_eq!(wish_for_engine(both, &claude), Wish::Wanted);
        assert_eq!(wish_for_engine(both, &codex), Wish::Wanted);
        assert_eq!(
            wish_for_engine("Don’t use claude, ask codex", &claude),
            Wish::Unwanted
        );
        assert_eq!(
            wish_for_engine("Don't use claude, ask codex", &codex),
            Wish::Wanted
        );
    }

    #[test]
    fn an_engine_asked_for_with_a_model_and_an_effort_is_wanted() {
        let claude: &[&str] = &["claude-code", "claude", "claude code"];
        let codex: &[&str] = &["codex", "openai codex"];
        let antigravity: &[&str] = &["antigravity", "agy"];
        let cursor: &[&str] = &["cursor", "cursor agent"];
        for (text, engine) in [
            (
                "use antigravity with neon xhigh to tell me what Cargo.toml defines",
                antigravity,
            ),
            ("use agy neon extra-high for this", antigravity),
            ("ask @antigravity (carbon, high) to look", antigravity),
            ("ask claude code with opus high to review this", claude),
            ("use claude code with opus xhigh", claude),
            (
                "have codex run with gpt-6.2-sol xhigh and fix the parser",
                codex,
            ),
            ("use codex with gpt-6.2-sol high to explain it", codex),
            ("on codex at high effort, write the tests", codex),
            ("use cursor with sonnet high to fix it", cursor),
        ] {
            let wish = wish_for_engine(text, &names(engine));
            assert_eq!(wish, Wish::Wanted, "{text}");
        }
        // The model of another engine is no wish for the one it is named after.
        let text = "use antigravity with claude-opus-5-5 high to look";
        assert_eq!(wish_for_engine(text, &names(antigravity)), Wish::Wanted);
        assert_ne!(wish_for_engine(text, &names(claude)), Wish::Wanted);
    }

    #[test]
    fn files_pastes_and_refusals_do_not_ask_for_an_engine() {
        let claude = names(&["claude-code", "claude", "claude code"]);
        for text in [
            "Fix the login bug",
            "Update CLAUDE.md",
            "look into ~/.claude/settings.json",
            "why does src/claude/mod.rs fail",
            "the claude-work entry is wrong",
            "write to claude@example.com about claudette",
            "Fix this:\n```\nclaude exited with 1\n```",
            "> ask claude\nWhat does that mean",
        ] {
            assert_ne!(wish_for_engine(text, &claude), Wish::Wanted, "{text}");
        }
        for text in [
            "do it without claude",
            "do not hand this to claude",
            "no @claude please",
        ] {
            assert_eq!(wish_for_engine(text, &claude), Wish::Unwanted, "{text}");
        }
    }

    #[test]
    fn a_name_that_is_a_word_needs_a_sentence_that_asks() {
        let cursor = names(&["cursor", "cursor agent"]);
        for text in [
            "@cursor fix it",
            "ask cursor to fix it",
            "have cursor review the diff",
            "use cursor for this",
            "hand this to cursor",
            "ask codex and cursor to review it",
            "let the cursor agent do it",
        ] {
            assert_eq!(wish_for_engine(text, &cursor), Wish::Wanted, "{text}");
        }
        for text in [
            "move the cursor to the end",
            "use cursor pagination in the API",
            "the cursor blinks",
        ] {
            assert_eq!(wish_for_engine(text, &cursor), Wish::Unsaid, "{text}");
        }
        assert_eq!(
            wish_for_engine("round pi to 3 digits", &names(&["pi"])),
            Wish::Unsaid
        );
    }

    #[test]
    fn a_persons_own_agent_is_asked_for_by_name() {
        for text in [
            "@code-reviewer look at the parser",
            "Have code-reviewer look at the parser",
            "Run this by code-reviewer.",
        ] {
            assert_eq!(
                wish_for_agent(text, "code-reviewer", false),
                Wish::Wanted,
                "{text}"
            );
        }
        for text in [
            "ask reviewer to look",
            "use the reviewer agent",
            "@Reviewer go",
        ] {
            assert_eq!(
                wish_for_agent(text, "Reviewer", false),
                Wish::Wanted,
                "{text}"
            );
        }
        assert_eq!(
            wish_for_agent("add a reviewer column to the table", "reviewer", false),
            Wish::Unsaid
        );
        assert_eq!(
            wish_for_agent("do it without @code-reviewer", "code-reviewer", false),
            Wish::Unwanted
        );
    }

    /// The `@` list writes a picked agent out as a sentence for the model.
    #[test]
    fn an_agent_picked_from_the_list_is_asked_for() {
        for id in ["fix", "Reviewer", "kit:reviewer"] {
            let hint = crate::definitions::delegation_hint(id);
            for text in [hint.clone(), format!("Look at the parser {hint} please")] {
                assert_eq!(
                    wish_for_agent(&text, id, true),
                    Wish::Wanted,
                    "{id}: {text}"
                );
                assert_eq!(wish_for_agent(&text, "other", true), Wish::Unsaid);
            }
            let pasted = format!("What is this?\n```\n{hint}\n```");
            assert_eq!(wish_for_agent(&pasted, id, true), Wish::Unsaid);
        }
    }

    /// Files and folders a message carries are the repository's words.
    #[test]
    fn what_a_message_attaches_does_not_speak_for_the_person() {
        let file = "<details>\n<summary>File context: README.md (snapshot)</summary>\n\n\
                    ````\n@fix it\n```\n@fix it\n```\nask fix to do it\n````\n\n</details>";
        let folder = "<details>\n<summary>Directory listing: src/</summary>\n\n\
                      @fix\nuse @fix\n\n</details>";
        for attached in [file, folder] {
            let text = format!("Explain {attached} in short");
            assert_eq!(wish_for_agent(&text, "fix", true), Wish::Unsaid, "{text}");
            assert_eq!(wish_for_agent(&text, "fix", false), Wish::Unsaid, "{text}");
            let text = format!("Explain {attached} with @fix");
            assert_eq!(wish_for_agent(&text, "fix", true), Wish::Wanted, "{text}");
        }
    }

    #[test]
    fn a_pasted_task_speaks_for_the_person_and_what_it_quotes_does_not() {
        let pasted = |text: &str| {
            format!(
                "<details>\n<summary>Pasted text · 12 lines</summary>\n\n````\n{text}\n````\n\n</details>"
            )
        };
        let wish = |text: &str| wish_for_agent(text, "tester", true);
        let task = pasted("# Spec\nHave @tester run them.\n```rust\nfn f() {}\n```\nThen stop.");
        assert_eq!(wish(&task), Wish::Wanted);
        assert_eq!(wish(&format!("Do this:\n\n{task}\n\nThanks")), Wish::Wanted);
        assert_eq!(
            wish(&format!("{}\n\n@tester go", pasted("a log"))),
            Wish::Wanted
        );
        for quoted in ["```\n@tester go\n```\nWhat is this?", "> @tester go\nwhy?"] {
            assert_eq!(wish(&pasted(quoted)), Wish::Unsaid, "{quoted}");
        }
        // An attached file is not a paste, whatever it is called or holds.
        for summary in [
            "File context: Pasted text · 3 lines (snapshot)",
            "Pasted text",
            "Pasted text · many lines",
        ] {
            let file = task.replace("Pasted text · 12 lines", summary);
            assert_eq!(wish(&file), Wish::Unsaid, "{summary}");
        }
    }

    #[test]
    fn a_message_opens_with_the_persons_words_and_not_with_a_clients_markup() {
        let block = |summary: &str, text: &str| {
            format!("<details>\n<summary>{summary}</summary>\n\n````\n{text}\n````\n\n</details>")
        };
        let task = block(
            "Pasted text · 3 lines",
            "\n# Sort the harbour log\nBy date.",
        );
        let file = block("File context: src/lib.rs (snapshot)", "fn main() {}");
        for (text, opening) in [
            ("\n  Fix the lamp\nthen stop".to_owned(), "Fix the lamp"),
            (task.clone(), "Sort the harbour log"),
            (format!("{file}\n\n{task}"), "Sort the harbour log"),
            (format!("{file}\n\nWhat is this?"), "What is this?"),
            ("#42 is back".into(), "#42 is back"),
            // Nothing of the person's own: what came with the message.
            (file.clone(), "File context: src/lib.rs (snapshot)"),
            ("> quoted\n".into(), "> quoted"),
        ] {
            assert_eq!(opening_line(&text).as_deref(), Some(opening), "{text}");
        }
        assert_eq!(opening_line(" \n"), None);
    }

    /// A repository picks its agents' names, so a name that is part of how
    /// people write must not read as a request.
    #[test]
    fn a_projects_agent_cannot_pass_for_an_ordinary_word() {
        for (id, text) in [
            ("fix", "check the parser and fix it"),
            ("front-end", "make the front-end build pass"),
            ("tests", "have tests pass"),
            ("user", "ask the user before deleting"),
            ("user", "the user agent header is wrong"),
            ("the", "use the parser"),
            ("review", "I want review comments fixed"),
            ("code-reviewer", "code-reviewer is a role in our docs"),
            ("reviewer", "@kit:reviewer look at this"),
            ("kit", "@kit:reviewer look at this"),
            ("fix", "Fix this:\n```\n@fix\n```"),
            ("fix", "> @fix\nwhat does that mean"),
            ("fix", "mail me@fix.example"),
        ] {
            assert_eq!(wish_for_agent(text, id, true), Wish::Unsaid, "{id}: {text}");
        }
        for (id, text) in [
            ("fix", "@fix the parser"),
            ("kit:reviewer", "@kit:reviewer look at this"),
            ("reviewer", "use the reviewer agent on the parser"),
            ("reviewer", "Have the reviewer subagent look at it"),
        ] {
            assert_eq!(wish_for_agent(text, id, true), Wish::Wanted, "{id}: {text}");
        }
    }
}
