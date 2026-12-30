//! Where in a file an `edit`'s `old` was found: the lines to name when it is
//! there more than once, and whether changing it would cut a number or a
//! word in two.

use haarness_core::{CoreError, CoreResult};
use std::ops::Range;

/// How many lines a refusal names before it only counts the rest.
const LINES_NAMED: usize = 10;

/// The longest `old`, in characters, that may be a fragment quoted from
/// memory. A longer one carries enough of the file to be meant as it is.
const FRAGMENT_CHARS: usize = 40;

/// The lines, counted from 1, that the byte offsets `starts` of `text` are
/// on. The offsets are in order, as a search finds them.
pub(super) fn lines_of(text: &str, starts: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut line = 1;
    let mut counted = 0;
    starts
        .into_iter()
        .map(|start| {
            line += text.as_bytes()[counted..start]
                .iter()
                .map(|byte| usize::from(*byte == b'\n'))
                .sum::<usize>();
            counted = start;
            line
        })
        .collect()
}

/// `lines` as a refusal says them: `at lines 3, 8`, the first few of many.
/// Several matches on one line name it once.
pub(super) fn at_lines(lines: &[usize]) -> String {
    let mut distinct = lines.to_vec();
    distinct.dedup();
    let named = distinct
        .iter()
        .take(LINES_NAMED)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match distinct.len().saturating_sub(LINES_NAMED) {
        0 if distinct.len() == 1 => format!("all on line {named}"),
        0 => format!("at lines {named}"),
        1 => format!("at lines {named} and 1 more"),
        more => format!("at lines {named} and {more} more"),
    }
}

/// Refuses an edit whose short `old` begins or ends inside a number, or
/// inside a word with letters beyond ASCII, at any of `places` in `text`:
/// `80` found in `8080`, `caf` in `café`. Such an `old` was most likely
/// quoted from memory, and the change would leave half of the other value
/// behind. ASCII names are left alone, where changing a part (`get_` in
/// `get_user`) is a usual edit. `which` is how the refusal calls the `old`,
/// and `named` the file.
pub(super) fn refuse_cut<'a>(
    text: &str,
    old: &str,
    places: impl IntoIterator<Item = &'a Range<usize>>,
    which: &str,
    named: &str,
) -> CoreResult<()> {
    if old.trim_matches(['\r', '\n']).contains('\n') || old.chars().count() > FRAGMENT_CHARS {
        return Ok(());
    }
    for place in places {
        let cut = cut_at(text, place.start).map(|token| (token, "starts"));
        let cut = cut.or_else(|| cut_at(text, place.end).map(|token| (token, "ends")));
        if let Some((token, edge)) = cut {
            let line = lines_of(text, [place.start])[0];
            let kind = if token.bytes().all(|byte| byte.is_ascii_digit()) {
                "number"
            } else {
                "word"
            };
            return Err(CoreError::Tool(format!(
                "{which} {edge} inside the {kind} {} on line {line} of {named}, so the change would cut it in two; nothing was changed. Read the file and give old with the whole {kind} and some of the text around it",
                shortened(token)
            )));
        }
    }
    Ok(())
}

/// The number or word of `text` the byte offset `at` lies inside, when
/// cutting there is likely a mistake.
fn cut_at(text: &str, at: usize) -> Option<&str> {
    let before = text[..at].chars().next_back()?;
    let after = text[at..].chars().next()?;
    if before.is_ascii_digit() && after.is_ascii_digit() {
        return Some(run_around(text, at, |c| c.is_ascii_digit()));
    }
    if !(in_word(before) && in_word(after)) {
        return None;
    }
    let word = run_around(text, at, in_word);
    (!word.is_ascii()).then_some(word)
}

/// The longest stretch of `text` around `at` whose characters all `belong`.
fn run_around(text: &str, at: usize, belong: impl Fn(char) -> bool) -> &str {
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| belong(*c))
        .last()
        .map_or(at, |(index, _)| index);
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !belong(*c))
        .map_or(text.len(), |(index, _)| at + index);
    &text[start..end]
}

/// A letter of a script that puts spaces between its words, or an accent
/// written as a character of its own after the letter it belongs to.
fn in_word(c: char) -> bool {
    is_accent(c) || (c.is_alphabetic() && !runs_words_together(c))
}

fn is_accent(c: char) -> bool {
    matches!(
        c,
        '\u{300}'..='\u{36f}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe20}'..='\u{fe2f}'
    )
}

/// Chinese, Japanese, Korean, Thai, Lao, Khmer and Burmese write words
/// without spaces or with endings attached: an `old` beside another letter
/// there says nothing about a cut.
fn runs_words_together(c: char) -> bool {
    matches!(
        c,
        '\u{e00}'..='\u{eff}'
            | '\u{1000}'..='\u{109f}'
            | '\u{1100}'..='\u{11ff}'
            | '\u{1780}'..='\u{17ff}'
            | '\u{2e80}'..='\u{a4cf}'
            | '\u{a960}'..='\u{a97f}'
            | '\u{a9e0}'..='\u{a9ff}'
            | '\u{aa60}'..='\u{aa7f}'
            | '\u{ac00}'..='\u{d7ff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff65}'..='\u{ffdc}'
            | '\u{1b000}'..='\u{1b16f}'
            | '\u{20000}'..='\u{3ffff}'
    )
}

fn shortened(token: &str) -> String {
    const SHOWN: usize = 60;
    if token.chars().count() <= SHOWN {
        return token.to_owned();
    }
    token.chars().take(SHOWN).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(text: &str, old: &str) -> Option<String> {
        let places: Vec<_> = text
            .match_indices(old)
            .map(|(start, found)| start..start + found.len())
            .collect();
        assert!(!places.is_empty(), "{old:?} is not in {text:?}");
        refuse_cut(text, old, &places, "old", "f.txt")
            .err()
            .map(|error| error.to_string())
    }

    #[test]
    fn lines_are_counted_from_one_and_named_once() {
        let text = "a\nb a\na a\n";
        let starts = text.match_indices('a').map(|(start, _)| start);
        let lines = lines_of(text, starts);
        assert_eq!(lines, [1, 2, 3, 3]);
        assert_eq!(at_lines(&lines), "at lines 1, 2, 3");
        assert_eq!(at_lines(&[4, 4]), "all on line 4");
        let many: Vec<usize> = (1..=11).collect();
        assert_eq!(
            at_lines(&many),
            "at lines 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 and 1 more"
        );
        let many: Vec<usize> = (1..=250).collect();
        assert!(at_lines(&many).ends_with("9, 10 and 240 more"));
    }

    #[test]
    fn a_fragment_that_cuts_a_number_is_refused() {
        for (text, old, number) in [
            ("port = 8080\n", "80", "8080"),
            ("a\nport = 8080\n", "port = 80", "8080"),
            ("timeout: 1500ms", "500ms", "1500"),
            ("v0.1.30", "0.1.3", "30"),
        ] {
            let refused = refusal(text, old).unwrap_or_else(|| panic!("{old:?} in {text:?}"));
            assert!(
                refused.contains(&format!("inside the number {number} on line")),
                "{refused}"
            );
        }
        for (text, old) in [
            ("port = 8080\n", "8080"),
            ("v1.2.3", "1.2"),
            ("sha a1b2c3", "a1b"),
            ("x = 10;", "= 10"),
            ("item1 item2", "item1"),
        ] {
            assert_eq!(refusal(text, old), None, "{old:?} in {text:?}");
        }
    }

    #[test]
    fn a_fragment_that_cuts_an_accented_word_is_refused() {
        for (text, old, word) in [
            ("un café noir", "caf", "café"),
            ("das Größenlimit", "enlimit", "Größenlimit"),
            ("приветствие", "привет", "приветствие"),
            ("cafe\u{301} noir", "cafe", "cafe\u{301}"),
        ] {
            let refused = refusal(text, old).unwrap_or_else(|| panic!("{old:?} in {text:?}"));
            assert!(
                refused.contains(&format!("inside the word {word} on line 1")),
                "{refused}"
            );
        }
        for (text, old) in [
            ("un café noir", "café"),
            // A part of an ASCII name is a usual edit.
            ("get_user_name()", "get_user"),
            ("foobar", "foo"),
            // Scripts whose words touch.
            ("中文字符", "文字"),
            ("사용자가", "사용자"),
            ("ภาษาไทย", "ไทย"),
            ("使用API调用", "API"),
        ] {
            assert_eq!(refusal(text, old), None, "{old:?} in {text:?}");
        }
    }

    #[test]
    fn an_old_with_enough_of_the_file_in_it_is_taken_as_meant() {
        let text = "const RETRIES_BEFORE_THE_SERVER_GIVES_UP: u32 = 100;\n";
        assert_eq!(
            refusal(text, "RETRIES_BEFORE_THE_SERVER_GIVES_UP: u32 = 1"),
            None
        );
        assert_eq!(refusal("a = 1\nb = 200\n", "a = 1\nb = 2"), None);
    }
}
