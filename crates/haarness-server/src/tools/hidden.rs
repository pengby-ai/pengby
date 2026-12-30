//! Keeps the credentials Pengby hides from a model in the files that hold
//! them. What the model reads of such a file has [`HIDDEN`] in a
//! credential's place; written back, that text would replace the real one.

use std::borrow::Cow;

use haarness_core::redact::output::{HIDDEN, credentials};
use haarness_core::{CoreError, CoreResult};

fn marks(text: &str) -> usize {
    text.matches(HIDDEN).count()
}

/// Refuses to turn `before`, what the file `named` holds, into `after` when
/// that writes the mark of a hidden credential where the file has one. A
/// file that only mentions the mark is written as asked.
pub(super) fn keep(named: &str, before: &str, after: &str) -> CoreResult<()> {
    if marks(after) <= marks(before) || matches!(credentials(before), Cow::Borrowed(_)) {
        return Ok(());
    }
    Err(CoreError::Tool(format!(
        "{named} was not changed: the new text says {HIDDEN} where the file holds the real value, which would be lost. Edit only the lines around it, or set that value with a shell command"
    )))
}

/// Refuses an `old` text (`which` of the call) that quotes the mark, which
/// no file holds: better said than that it was not found.
pub(super) fn refuse_quoted(named: &str, text: &str, old: &str, which: &str) -> CoreResult<()> {
    if marks(old) == 0 || marks(text) > 0 {
        return Ok(());
    }
    Err(CoreError::Tool(format!(
        "{which} quotes {HIDDEN}, which stands for a value {named} holds and Pengby does not show; quote only the text beside it"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_credential_is_never_written_over_the_real_one() {
        let real = "HOST=db\nDB_PASSWORD=tulip-42!\n";
        let shown = credentials(real).into_owned();
        assert_ne!(shown, real);
        let error = keep(".env", real, &shown).unwrap_err().to_string();
        assert!(error.contains(".env was not changed"), "{error}");
        // Taking the line out, or putting a new value in, is an edit as any.
        keep(".env", real, "HOST=db\n").unwrap();
        keep(".env", real, "HOST=db\nDB_PASSWORD=other-value\n").unwrap();
        // A file without credentials may say the words.
        keep("notes.md", "Notes\n", &format!("It shows {HIDDEN}.\n")).unwrap();
    }

    #[test]
    fn an_old_text_that_quotes_the_mark_is_told_apart_from_one_not_found() {
        let quoted = format!("DB_PASSWORD={HIDDEN}");
        let error = refuse_quoted(".env", "DB_PASSWORD=tulip-42!\n", &quoted, "old")
            .unwrap_err()
            .to_string();
        assert!(error.contains("quote only the text beside it"), "{error}");
        refuse_quoted("notes.md", &quoted, &quoted, "old").unwrap();
        refuse_quoted(".env", "A=1\n", "A=1", "old").unwrap();
    }
}
