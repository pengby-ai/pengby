//! Rule files of Claude Code compatibility: the Markdown files under a
//! folder's `.claude/rules`, at any depth, beside its `CLAUDE.md`. One whose
//! frontmatter lists `paths` counts only for the files they match, seen from
//! the folder that holds `.claude`; any other counts for all of that folder.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{MAX_FILE_BYTES, read_small};

/// The most rule files read of one folder.
const MOST_FILES: usize = 100;
/// How deep below `.claude/rules` a rule file may lie.
const DEEPEST: usize = 8;

/// A rule file that is not used, and why.
pub type Unused = (PathBuf, String);

/// One rule file and the files it is for.
struct Rule {
    path: PathBuf,
    /// Empty for a rule that is for every file.
    paths: Vec<Pattern>,
}

struct Pattern {
    glob: glob::Pattern,
    /// Written `!pattern`: takes files out again.
    leaves_out: bool,
}

/// The rules of `dir` that are for all of it, and the files left out
/// because their frontmatter does not say what they are for.
#[must_use]
pub fn for_all_of(dir: &Path) -> (Vec<PathBuf>, Vec<Unused>) {
    let (rules, unused) = read(dir);
    let general = rules
        .into_iter()
        .filter(|rule| rule.paths.is_empty())
        .map(|rule| rule.path)
        .collect();
    (general, unused)
}

/// The rules of `dir` whose `paths` match `file`, a file below it, and with
/// `general` those for all of `dir` too.
pub(super) fn for_file(dir: &Path, file: &Path, general: bool) -> Vec<PathBuf> {
    let Ok(relative) = file.strip_prefix(dir) else {
        return Vec::new();
    };
    let (rules, unused) = read(dir);
    for (path, reason) in unused {
        tracing::debug!(path = %path.display(), reason, "a rule file is not used");
    }
    rules
        .into_iter()
        .filter(|rule| {
            if rule.paths.is_empty() {
                general
            } else {
                matches(&rule.paths, relative)
            }
        })
        .map(|rule| rule.path)
        .collect()
}

/// Whether `path` is a rule file, by where it is.
fn is_rule(path: &Path) -> bool {
    let mut parts = path.components().map(std::path::Component::as_os_str);
    let mut before = parts.next();
    parts.any(|part| {
        let here = part == "rules" && before.is_some_and(|before| before == ".claude");
        before = Some(part);
        here
    })
}

/// What an instruction file says: a rule file without its frontmatter,
/// which is for Pengby, and any other as it is.
#[must_use]
pub fn body<'a>(path: &Path, content: &'a str) -> &'a str {
    if !is_rule(path) {
        return content;
    }
    crate::definitions::markdown(content).map_or(content, |(_, body)| body)
}

fn read(dir: &Path) -> (Vec<Rule>, Vec<Unused>) {
    let mut files = Vec::new();
    walk(
        &dir.join(".claude/rules"),
        0,
        &mut HashSet::new(),
        &mut files,
    );
    let mut rules = Vec::new();
    let mut unused = Vec::new();
    for path in files {
        // One that is too large says so where instruction files are judged.
        let too_large =
            fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_FILE_BYTES as u64);
        if too_large {
            let paths = Vec::new();
            rules.push(Rule { path, paths });
            continue;
        }
        let Some(content) = read_small(&path) else {
            unused.push((path, "it is not a text file".into()));
            continue;
        };
        match scope(&content) {
            Ok(paths) => rules.push(Rule { path, paths }),
            Err(reason) => unused.push((path, reason)),
        }
    }
    (rules, unused)
}

/// The Markdown files under `folder`, by name, each folder once however
/// links lead to it.
fn walk(folder: &Path, depth: usize, seen: &mut HashSet<PathBuf>, files: &mut Vec<PathBuf>) {
    if depth > DEEPEST || !crate::paths::canonicalize(folder).is_ok_and(|real| seen.insert(real)) {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| !haarness_protocol::macos_clutter(&entry.file_name()))
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if files.len() == MOST_FILES {
            return;
        }
        if path.is_dir() {
            walk(&path, depth + 1, seen, files);
        } else if path.is_file() && path.extension().is_some_and(|extension| extension == "md") {
            files.push(path);
        }
    }
}

/// The `paths` of a rule file's frontmatter: a list, or patterns with commas
/// between them. None of them is a rule for every file; anything else there
/// is a mistake, and the rule is left out rather than applied to all files.
fn scope(content: &str) -> Result<Vec<Pattern>, String> {
    let (front, _) = crate::definitions::markdown(content).map_err(|error| match error {
        crate::CoreError::Invalid(message) => message,
        error => error.to_string(),
    })?;
    let Some(value) = front.get("paths").map(|value| value.trim()) else {
        return Ok(Vec::new());
    };
    let written = match serde_json::from_str::<serde_json::Value>(value) {
        Ok(serde_json::Value::Null) => Vec::new(),
        Ok(serde_json::Value::Array(values)) => values
            .iter()
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or("its paths are not all text")?,
        Ok(serde_json::Value::Object(_)) => return Err("its paths are not a list".into()),
        _ => between_commas(value),
    };
    let mut patterns = Vec::new();
    for text in written {
        let text = text.trim();
        let (leaves_out, text) = text
            .strip_prefix('!')
            .map_or((false, text), |text| (true, text));
        let text = text.trim_start_matches("./").trim_start_matches('/');
        if text.is_empty() {
            continue;
        }
        let alternatives = crate::glob_braces::alternatives(text)
            .map_err(|error| format!("its path `{text}` is not valid: {error}"))?;
        for alternative in alternatives {
            // A folder stands for everything in it.
            let alternative = if alternative.ends_with('/') {
                format!("{alternative}**")
            } else {
                alternative
            };
            let glob = glob::Pattern::new(&alternative)
                .map_err(|error| format!("its path `{text}` is not valid: {}", error.msg))?;
            patterns.push(Pattern { glob, leaves_out });
        }
    }
    Ok(patterns)
}

/// `text` cut at the commas outside its braces.
fn between_commas(text: &str) -> Vec<String> {
    let mut depth = 0_usize;
    text.split(|character| {
        match character {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        character == ',' && depth == 0
    })
    .map(str::to_owned)
    .collect()
}

fn matches(patterns: &[Pattern], relative: &Path) -> bool {
    const HOW: glob::MatchOptions = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let met = |leaves_out: bool| {
        patterns
            .iter()
            .filter(|pattern| pattern.leaves_out == leaves_out)
            .any(|pattern| pattern.glob.matches_path_with(relative, HOW))
    };
    met(false) && !met(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> PathBuf {
        let root = crate::paths::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("haarness-rules-{}", uuid::Uuid::now_v7()));
        for (file, text) in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        root
    }

    fn names(root: &Path, files: &[PathBuf]) -> Vec<String> {
        files
            .iter()
            .map(|file| {
                file.strip_prefix(root.join(".claude/rules"))
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn a_rule_counts_for_the_files_its_paths_match_and_a_malformed_one_for_none() {
        let root = folder(&[
            (".claude/rules/style.md", "Use tabs."),
            (
                ".claude/rules/web/css.md",
                "---\npaths:\n  - \"web/**/*.{css,scss}\"\n  - '!web/vendor/**'\n---\nNo ids.",
            ),
            (
                ".claude/rules/handlers.md",
                "---\npaths: src/api/, lib/{a,b}.rs\n---\nLog errors.",
            ),
            (
                ".claude/rules/note.md",
                "---\ndescription: a note\n---\nSay hello.",
            ),
            (".claude/rules/open.md", "---\npaths: a.rs\nnever closed"),
            (".claude/rules/map.md", "---\npaths:\n  a: b\n---\nx"),
            (".claude/rules/class.md", "---\npaths: \"src/[a\"\n---\nx"),
            (".claude/rules/._style.md", "x"),
            (".claude/rules/readme.txt", "x"),
        ]);
        let (general, unused) = for_all_of(&root);
        assert_eq!(names(&root, &general), ["note.md", "style.md"]);
        let unused: Vec<PathBuf> = unused.into_iter().map(|(path, _)| path).collect();
        assert_eq!(names(&root, &unused), ["class.md", "map.md", "open.md"]);
        for (file, rules) in [
            ("web/site/main.scss", &["web/css.md"][..]),
            ("web/vendor/main.css", &[]),
            ("web/main.ts", &[]),
            ("src/api/deep/list.rs", &["handlers.md"]),
            ("lib/b.rs", &["handlers.md"]),
            ("lib/c.rs", &[]),
        ] {
            assert_eq!(
                names(&root, &for_file(&root, &root.join(file), false)),
                rules,
                "{file}"
            );
        }
        assert_eq!(
            names(&root, &for_file(&root, &root.join("lib/a.rs"), true)),
            ["handlers.md", "note.md", "style.md"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_rule_is_told_without_its_frontmatter_and_other_files_whole() {
        let text = "---\npaths: a\n---\nBody\n";
        assert_eq!(body(Path::new("/p/.claude/rules/x/a.md"), text), "Body\n");
        assert_eq!(body(Path::new("/p/AGENTS.md"), text), text);
        assert_eq!(body(Path::new("/p/rules/a.md"), text), text);
    }
}
