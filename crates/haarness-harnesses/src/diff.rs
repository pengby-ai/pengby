//! File changes as Pengby shows them, from what engines report: whole texts,
//! or the hunks of a unified diff.

use std::path::Path;

use haarness_protocol::{FileDiff, FileDiffStatus};
use serde_json::Value;
use similar::TextDiff;

/// Texts up to this size are kept whole; a larger file's change is kept as
/// hunks.
const TEXT_KEPT: usize = 64 * 1024;
/// The most of a diff that is kept.
const PATCH_KEPT: usize = 128 * 1024;

/// `path` from the chat's folder when it is inside it, written with `/`.
pub fn shown_path(cwd: &Path, path: &str) -> String {
    let full = Path::new(path);
    let inside = full
        .strip_prefix(cwd)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            // Engines often report the folder's real path (`/private/tmp`).
            let real = haarness_core::paths::canonicalize(cwd).ok()?;
            full.strip_prefix(real).ok().map(Path::to_path_buf)
        });
    match inside {
        Some(inside) if !inside.as_os_str().is_empty() => {
            let inside = inside.to_string_lossy();
            if cfg!(windows) {
                inside.replace('\\', "/")
            } else {
                inside.into_owned()
            }
        }
        _ => path.to_owned(),
    }
}

/// The change from `before` to `after`. No `before` is a new file and no
/// `after` a removed one.
pub fn from_texts(file: &str, before: Option<&str>, after: Option<&str>) -> FileDiff {
    let status = match (before, after) {
        (None, _) => FileDiffStatus::Added,
        (_, None) => FileDiffStatus::Deleted,
        _ => FileDiffStatus::Modified,
    };
    let (old, new) = (before.unwrap_or_default(), after.unwrap_or_default());
    let diff = TextDiff::from_lines(old, new);
    let (mut additions, mut deletions) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => additions += 1,
            similar::ChangeTag::Delete => deletions += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    let whole = old.len() <= TEXT_KEPT && new.len() <= TEXT_KEPT;
    let (patch, truncated) = if whole {
        (None, false)
    } else {
        let (patch, cut) = bounded(&diff.unified_diff().context_radius(3).to_string());
        (Some(patch), cut)
    };
    FileDiff {
        file: file.to_owned(),
        status,
        additions,
        deletions,
        patch,
        before: before.filter(|_| whole).map(ToOwned::to_owned),
        after: after.filter(|_| whole).map(ToOwned::to_owned),
        binary: false,
        truncated,
    }
}

/// A change given as the hunks of a unified diff, with or without the lines
/// that name the files.
pub fn from_hunks(file: &str, status: FileDiffStatus, hunks: &str) -> FileDiff {
    let body = hunks
        .find("@@")
        .filter(|start| *start == 0 || hunks[..*start].ends_with('\n'))
        .map_or(hunks, |start| &hunks[start..]);
    let count = |sign: char| body.lines().filter(|line| line.starts_with(sign)).count() as u64;
    let (patch, truncated) = bounded(body);
    FileDiff {
        file: file.to_owned(),
        status,
        additions: count('+'),
        deletions: count('-'),
        patch: Some(patch),
        before: None,
        after: None,
        binary: false,
        truncated,
    }
}

/// Hunks given as a list of `{oldStart, oldLines, newStart, newLines, lines}`.
pub(crate) fn structured_hunks(hunks: &Value) -> Option<String> {
    use std::fmt::Write as _;
    let hunks = hunks.as_array().filter(|hunks| !hunks.is_empty())?;
    let mut text = String::new();
    for hunk in hunks {
        let number = |key: &str| hunk[key].as_u64().unwrap_or_default();
        let _ = writeln!(
            text,
            "@@ -{},{} +{},{} @@",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines")
        );
        for line in hunk["lines"].as_array()? {
            let _ = writeln!(text, "{}", line.as_str()?);
        }
    }
    Some(text)
}

/// `patch` up to the last whole line that fits, and whether that cut it.
fn bounded(patch: &str) -> (String, bool) {
    if patch.len() <= PATCH_KEPT {
        return (patch.to_owned(), false);
    }
    let end = patch.as_bytes()[..PATCH_KEPT]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |end| end + 1);
    (patch[..end].to_owned(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_small_change_keeps_both_texts() {
        let diff = from_texts("a.txt", Some("one\ntwo\n"), Some("one\n2\nthree\n"));
        assert_eq!(diff.status, FileDiffStatus::Modified);
        assert_eq!((diff.additions, diff.deletions), (2, 1));
        assert_eq!(diff.after.as_deref(), Some("one\n2\nthree\n"));
        assert!(diff.patch.is_none() && !diff.truncated);
        let new = from_texts("b.txt", None, Some("hi"));
        assert_eq!((new.status, new.additions), (FileDiffStatus::Added, 1));
        let gone = from_texts("c.txt", Some("bye\n"), None);
        assert_eq!((gone.status, gone.deletions), (FileDiffStatus::Deleted, 1));
    }

    #[test]
    fn a_large_files_change_is_kept_as_hunks() {
        let before = "same line\n".repeat(20_000);
        let after = format!("{before}one more\n");
        let diff = from_texts("big.txt", Some(&before), Some(&after));
        assert!(diff.before.is_none() && diff.after.is_none());
        assert!(diff.patch.unwrap().contains("+one more"));
        assert!(!diff.truncated);
        let rewritten = from_texts("big.txt", None, Some(&"ünïcode\n".repeat(50_000)));
        assert!(rewritten.truncated);
        assert!(rewritten.patch.unwrap().len() <= PATCH_KEPT);
        assert_eq!(rewritten.additions, 50_000);
    }

    #[test]
    fn hunks_are_counted_without_their_file_names() {
        let diff = from_hunks(
            "a.rs",
            FileDiffStatus::Modified,
            "--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n+more\n",
        );
        assert_eq!((diff.additions, diff.deletions), (2, 1));
        assert!(diff.patch.unwrap().starts_with("@@ -1,2"));
        let listed = structured_hunks(&json!([
            {"oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1, "lines": ["-a", "+b"]}
        ]))
        .unwrap();
        assert_eq!(listed, "@@ -1,1 +1,1 @@\n-a\n+b\n");
        assert!(structured_hunks(&json!([])).is_none());
    }

    #[test]
    fn a_path_is_shown_from_the_chats_folder() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("src").join("a.rs");
        assert_eq!(shown_path(root.path(), file.to_str().unwrap()), "src/a.rs");
        let real = haarness_core::paths::canonicalize(root.path())
            .unwrap()
            .join("b.rs");
        assert_eq!(shown_path(root.path(), real.to_str().unwrap()), "b.rs");
        assert_eq!(
            shown_path(root.path(), "/elsewhere/c.rs"),
            "/elsewhere/c.rs"
        );
        assert_eq!(shown_path(root.path(), "relative.rs"), "relative.rs");
    }
}
