//! What Pengby answers by itself when an engine asks over ACP.
//!
//! This holds at the client's boundary only: it decides the requests an
//! engine sends, not what the engine does without asking.

use std::path::{Component, Path, PathBuf};

use haarness_core::{resolve_permission_entry, resolve_permission_path};

/// Folders and files that decide what runs later. Changing one is always
/// for the person to approve.
const DECIDES_WHAT_RUNS: &[&str] = &[
    ".git",
    ".pengby",
    ".haarness",
    ".claude",
    ".codex",
    ".gemini",
    ".cursor",
    ".vscode",
    "pengby.json",
    "pengby.jsonc",
    "haarness.json",
    "haarness.jsonc",
    ".mcp.json",
    ".envrc",
];

/// Lets an engine work on the project's files without asking a person.
#[derive(Debug, Clone)]
pub struct BoundaryPolicy {
    workspace: PathBuf,
    edits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// A person decides; why the policy does not, in a sentence.
    Ask(&'static str),
}

impl BoundaryPolicy {
    /// Allows reads inside `workspace`, and `edits` there too when set.
    pub fn new(workspace: &Path, edits: bool) -> Self {
        Self {
            workspace: workspace.to_path_buf(),
            edits,
        }
    }

    /// Decides a request to use `tool` (Pengby's name for it) on `paths`.
    pub fn decide(&self, tool: &str, paths: &[String]) -> Verdict {
        let edits = match tool {
            "read" | "list" | "glob" | "grep" => false,
            "edit" | "write" | "apply_patch" => true,
            _ => return Verdict::Ask("Only reading and editing project files is allowed unasked."),
        };
        if edits && !self.edits {
            return Verdict::Ask("Edits are not allowed unasked.");
        }
        if paths.is_empty() {
            return Verdict::Ask("The engine did not say which files it means.");
        }
        let root = haarness_core::paths::canonicalize(&self.workspace)
            .unwrap_or_else(|_| self.workspace.clone());
        for path in paths {
            // Links are followed first, so one in the project that leads
            // out of it does not count as inside.
            let real = resolve_permission_path(&root, path);
            let Ok(inside) = real.strip_prefix(&root) else {
                return Verdict::Ask("It reaches outside the project folder.");
            };
            let entry = resolve_permission_entry(&root, path);
            let named = entry.strip_prefix(&root).unwrap_or(&entry);
            if edits && (decides_what_runs(inside) || decides_what_runs(named)) {
                return Verdict::Ask("It changes settings that decide what runs.");
            }
        }
        Verdict::Allow
    }
}

/// Whether `path`, links followed, lies outside `folder`.
pub(crate) fn outside(folder: &Path, path: &str) -> bool {
    let root = haarness_core::paths::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    !resolve_permission_path(&root, path).starts_with(&root)
}

fn decides_what_runs(inside: &Path) -> bool {
    inside.components().any(|part| match part {
        Component::Normal(name) => name.to_str().is_none_or(|name| {
            DECIDES_WHAT_RUNS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
        }),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn work_on_project_files_is_allowed_and_nothing_else() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("a.rs"), "").unwrap();
        let policy = BoundaryPolicy::new(project.path(), true);
        let full = project.path().join("src/new.rs");
        assert_eq!(policy.decide("read", &paths(&["a.rs"])), Verdict::Allow);
        assert_eq!(
            policy.decide("write", &paths(&[full.to_str().unwrap()])),
            Verdict::Allow
        );
        for (tool, asked) in [
            ("bash", &["a.rs"][..]),
            ("edit", &[]),
            ("edit", &["../a.rs"]),
            ("read", &["/etc/hosts"]),
            ("edit", &["a.rs", "/etc/hosts"]),
            ("write", &[".git/hooks/pre-commit"]),
            ("write", &["sub/.GIT/config"]),
            ("edit", &["pengby.json"]),
        ] {
            assert!(
                matches!(policy.decide(tool, &paths(asked)), Verdict::Ask(_)),
                "{tool} {asked:?}"
            );
        }
        let reads = BoundaryPolicy::new(project.path(), false);
        assert_eq!(reads.decide("grep", &paths(&["."])), Verdict::Allow);
        assert!(matches!(
            reads.decide("edit", &paths(&["a.rs"])),
            Verdict::Ask(_)
        ));
        // Reading settings is no change to them.
        assert_eq!(
            reads.decide("read", &paths(&["pengby.json"])),
            Verdict::Allow
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_outside() {
        let project = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".git")).unwrap();
        let link = |target: &Path, name: &str| {
            std::os::unix::fs::symlink(target, project.path().join(name)).unwrap();
        };
        link(elsewhere.path(), "out");
        link(&project.path().join(".git"), "hidden");
        let policy = BoundaryPolicy::new(project.path(), true);
        for path in ["out/new.rs", "out", "hidden/config"] {
            assert!(
                matches!(policy.decide("write", &paths(&[path])), Verdict::Ask(_)),
                "{path}"
            );
        }
    }
}
