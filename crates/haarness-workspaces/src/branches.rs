//! The branches of a project's folder: listing them, and putting the folder
//! on another one.
//!
//! A checkout only ever does what Git does unforced. Work that is not
//! committed comes along when the branches agree on the files it touches,
//! and stops the checkout when they do not. Ignored files stop it too, which
//! Git by itself would overwrite without a word.

use std::path::Path;

use chrono::DateTime;
use haarness_protocol::{
    VCS_BRANCHES_LIMIT, VcsBranch, VcsBranchesResponse, VcsCheckoutRequest, VcsCheckoutResponse,
};

use crate::{
    Result, WorkspaceError, commit_for_ref, git_branch, git_checked, git_command, git_optional,
    git_output, git_success, validate_branch, verify_commit,
};

/// What `for-each-ref` prints for each branch; [`branch_row`] reads it.
const COLUMNS: [&str; 7] = [
    "%(refname)",
    "%(symref)",
    "%(objectname)",
    "%(committerdate:unix)",
    "%(upstream:short)",
    "%(worktreepath)",
    "%(contents:subject)",
];

/// The branches of the repository `folder` is in. `dirty`, `fetching` and the
/// counts of changed files are left for the caller: they need the working
/// tree and the network.
///
/// Reads refs and commits only, so nothing the repository's configuration
/// names is run.
pub fn list(folder: &Path) -> Result<VcsBranchesResponse> {
    if git_optional(folder, ["rev-parse", "--is-inside-work-tree"])?
        .is_none_or(|inside| inside.trim() != "true")
    {
        return Ok(VcsBranchesResponse::default());
    }
    let current = git_branch(folder);
    let remotes = remotes(folder)?;
    let (mut branches, more_local) = read(folder, "refs/heads", &remotes, current.as_deref())?;
    let (remote, more_remote) = read(folder, "refs/remotes", &remotes, None)?;
    follow(folder, &mut branches)?;
    branches.extend(remote);
    Ok(VcsBranchesResponse {
        repository: true,
        commit: commit_for_ref(folder, "HEAD")?,
        default_branch: default_branch(folder, &branches),
        current,
        branches,
        truncated: more_local || more_remote,
        ..VcsBranchesResponse::default()
    })
}

/// Puts `folder` on the branch `request` names, making it first when asked.
pub fn switch(folder: &Path, request: &VcsCheckoutRequest) -> Result<VcsCheckoutResponse> {
    let branch = request.branch.trim();
    let base = request
        .base
        .as_deref()
        .map(str::trim)
        .filter(|base| !base.is_empty());
    if git_optional(folder, ["rev-parse", "--is-inside-work-tree"])?
        .is_none_or(|inside| inside.trim() != "true")
    {
        return Err(WorkspaceError::Invalid(
            "this folder is not in a Git repository, so it has no branches".into(),
        ));
    }
    if branch.is_empty() {
        return Err(WorkspaceError::Invalid("name the branch".into()));
    }
    let previous = git_branch(folder);
    if request.create {
        validate_branch(folder, branch)?;
        if branch_exists(folder, "refs/heads", branch)? {
            return Err(WorkspaceError::Conflict(format!(
                "there already is a branch named {branch}"
            )));
        }
        // The commit rather than the name: a branch that starts from
        // `origin/main` is not one that pushes there.
        let start = match base {
            Some(base) => Some(verify_commit(folder, base)?),
            None => commit_for_ref(folder, "HEAD")?,
        };
        let mut args = vec!["--no-track", "--create", branch];
        args.extend(start.as_deref());
        return run(folder, &args, branch, previous, true);
    }
    if base.is_some() {
        return Err(WorkspaceError::Invalid(
            "base is where a new branch starts; send create with it".into(),
        ));
    }
    if branch.starts_with('-') || branch.contains('\0') {
        return Err(WorkspaceError::Invalid("invalid Git branch name".into()));
    }
    if branch_exists(folder, "refs/heads", branch)? {
        return run(folder, &["--no-guess", branch], branch, previous, false);
    }
    if !branch_exists(folder, "refs/remotes", branch)? {
        return Err(WorkspaceError::NotFound(format!(
            "there is no branch named {branch}"
        )));
    }
    let Some((_, local)) = split_remote(branch, &remotes(folder)?) else {
        return Err(WorkspaceError::Invalid(format!(
            "{branch} belongs to no remote of this repository"
        )));
    };
    if branch_exists(folder, "refs/heads", &local)? {
        // The local branch is the person's own work on it; one that follows
        // something else only happens to share the name.
        let follows = upstream(folder, &local)?;
        if follows.as_deref() != Some(branch) {
            return Err(WorkspaceError::Conflict(format!(
                "there already is a local branch named {local}, and it {}. Switch to {local}, or create a branch with another name from {branch}",
                match follows {
                    Some(other) => format!("follows {other}"),
                    None => "follows no remote branch".to_owned(),
                }
            )));
        }
        return run(folder, &["--no-guess", &local], &local, previous, false);
    }
    // In full, so a tag of the same name is not what the branch follows.
    let followed = format!("refs/remotes/{branch}");
    run(
        folder,
        &["--track", "--create", &local, &followed],
        &local,
        previous,
        true,
    )
}

/// Runs the switch and reads where it led. A repository's `post-checkout`
/// hook can fail after the branch was switched, and Git then reports the
/// hook's failure as its own; the branch says which of the two it was.
fn run(
    folder: &Path,
    args: &[&str],
    branch: &str,
    previous: Option<String>,
    created: bool,
) -> Result<VcsCheckoutResponse> {
    // Git's `--no-overwrite-ignore` is what protects ignored files.
    let command = ["switch", "--no-overwrite-ignore", "--no-progress"]
        .into_iter()
        .chain(args.iter().copied());
    let output = git_output(folder, command)?;
    let said = refusal(&String::from_utf8_lossy(&output.stderr));
    let switched = git_branch(folder).as_deref() == Some(branch)
        && (previous.as_deref() != Some(branch) || output.status.success());
    if !switched {
        return Err(WorkspaceError::Conflict(if said.is_empty() {
            format!("Git did not switch to {branch} ({})", output.status)
        } else {
            said
        }));
    }
    Ok(VcsCheckoutResponse {
        branch: branch.to_owned(),
        commit: commit_for_ref(folder, "HEAD")?,
        previous,
        created,
        warning: (!output.status.success()).then(|| {
            if said.is_empty() {
                format!("a hook of the repository failed ({})", output.status)
            } else {
                said
            }
        }),
    })
}

/// Git's words without the marks a terminal gives them, and without a long
/// list of files past what a person reads.
fn refusal(stderr: &str) -> String {
    const LINES: usize = 24;
    let lines: Vec<&str> = stderr
        .lines()
        .map(|line| {
            line.strip_prefix("error: ")
                .or_else(|| line.strip_prefix("fatal: "))
                .unwrap_or(line)
                .trim_end()
        })
        .filter(|line| !line.is_empty() && *line != "Aborting")
        .collect();
    let mut words = lines[..lines.len().min(LINES)].join("\n");
    if lines.len() > LINES {
        words.push_str("\n…");
    }
    words
}

/// Asks every remote for its branches, without a question to anyone: a
/// remote that wants a password fails. Runs what the repository's
/// configuration names (its transport, its credential helpers), so only for a
/// project the person trusts. The command is for the caller to run and end.
pub fn fetch_command(folder: &Path) -> std::process::Command {
    let mut command = git_command(
        folder,
        [
            "fetch",
            "--all",
            "--quiet",
            "--no-recurse-submodules",
            "--no-auto-gc",
        ],
    );
    // SSH asks on the terminal the server was started from, whatever Git is
    // told, unless it knows nobody answers. A command the person chose
    // themselves stays theirs.
    if std::env::var_os("GIT_SSH_COMMAND").is_none()
        && std::env::var_os("GIT_SSH").is_none()
        && !git_success(folder, ["config", "--get", "core.sshCommand"]).unwrap_or(true)
    {
        command.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .stdin(std::process::Stdio::null());
    command
}

/// The top folder of the repository `folder` is in: what a fetch is shared by.
pub fn repository(folder: &Path) -> Result<Option<String>> {
    Ok(git_optional(
        folder,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?
    .map(|path| path.trim().to_owned())
    .filter(|path| !path.is_empty()))
}

/// Where a repository's folder is, without a look at its other branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// None when a commit is checked out by itself.
    pub branch: Option<String>,
    pub has_remote: bool,
}

/// The branch `folder` is on; nothing outside a working tree.
pub fn head(folder: &Path) -> Result<Option<Head>> {
    if git_optional(folder, ["rev-parse", "--is-inside-work-tree"])?
        .is_none_or(|inside| inside.trim() != "true")
    {
        return Ok(None);
    }
    Ok(Some(Head {
        branch: git_branch(folder),
        has_remote: !remotes(folder)?.is_empty(),
    }))
}

fn remotes(folder: &Path) -> Result<Vec<String>> {
    Ok(git_optional(folder, ["remote"])?
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect())
}

fn branch_exists(folder: &Path, namespace: &str, branch: &str) -> Result<bool> {
    git_success(
        folder,
        [
            "show-ref",
            "--verify",
            "--quiet",
            &format!("{namespace}/{branch}"),
        ],
    )
}

fn upstream(folder: &Path, branch: &str) -> Result<Option<String>> {
    Ok(git_optional(
        folder,
        [
            "for-each-ref",
            "--format=%(upstream:short)",
            &format!("refs/heads/{branch}"),
        ],
    )?
    .map(|name| name.trim().to_owned())
    .filter(|name| !name.is_empty()))
}

/// `origin/topic/one` as `origin` and `topic/one`. A remote's own name may
/// hold a slash, so the longest that fits is the one.
fn split_remote(name: &str, remotes: &[String]) -> Option<(String, String)> {
    remotes
        .iter()
        .filter_map(|remote| {
            let rest = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            (!rest.is_empty()).then(|| (remote.clone(), rest.to_owned()))
        })
        .max_by_key(|(remote, _)| remote.len())
}

/// The branches under `namespace`, the newest commit first, and whether there
/// are more than one listing holds.
fn read(
    folder: &Path,
    namespace: &str,
    remotes: &[String],
    current: Option<&str>,
) -> Result<(Vec<VcsBranch>, bool)> {
    let here = git_optional(folder, ["rev-parse", "--show-toplevel"])?
        .map(|path| path.trim().to_owned())
        .unwrap_or_default();
    // A remote's `HEAD` is an alias of one of its branches and is not listed,
    // so a few more are asked for than are kept.
    let count = VCS_BRANCHES_LIMIT + 1 + remotes.len();
    let output = git_checked(
        folder,
        [
            "for-each-ref",
            "--sort=refname",
            "--sort=-committerdate",
            &format!("--count={count}"),
            &format!("--format={}", COLUMNS.join("%00")),
            namespace,
        ],
    )?;
    let mut branches: Vec<VcsBranch> = output
        .lines()
        .filter_map(|row| branch_row(row, remotes, current, &here))
        .collect();
    let more = branches.len() > VCS_BRANCHES_LIMIT;
    branches.truncate(VCS_BRANCHES_LIMIT);
    Ok((branches, more))
}

fn branch_row(
    row: &str,
    remotes: &[String],
    current: Option<&str>,
    here: &str,
) -> Option<VcsBranch> {
    let mut columns = row.splitn(COLUMNS.len(), '\0');
    let reference = columns.next()?;
    let alias = columns.next()?;
    let commit = columns.next()?.to_owned();
    let time = columns.next()?;
    let upstream = columns.next()?;
    let worktree = columns.next()?;
    let subject = columns.next().unwrap_or_default();
    if !alias.is_empty() || commit.is_empty() {
        return None;
    }
    let (name, remote) = match reference.strip_prefix("refs/heads/") {
        Some(name) => (name, None),
        None => {
            let name = reference.strip_prefix("refs/remotes/")?;
            // Left behind by a remote that was removed: nothing to follow.
            (name, Some(split_remote(name, remotes)?.0))
        }
    };
    let current = remote.is_none() && current == Some(name);
    Some(VcsBranch {
        name: name.to_owned(),
        current,
        commit,
        subject: subject.to_owned(),
        committed_at: time
            .parse()
            .ok()
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
        ahead: None,
        behind: None,
        worktree: (!worktree.is_empty() && !current && worktree != here)
            .then(|| worktree.to_owned()),
        remote,
    })
}

/// How far each local branch is from the one it follows. Git counts commits
/// for this, so it is asked only about branches that follow something, and
/// about the newest of those.
fn follow(folder: &Path, branches: &mut [VcsBranch]) -> Result<()> {
    const COUNTED: usize = 100;
    let references: Vec<String> = branches
        .iter()
        .filter(|branch| branch.upstream.is_some())
        .take(COUNTED)
        .map(|branch| format!("refs/heads/{}", branch.name))
        .collect();
    if references.is_empty() {
        return Ok(());
    }
    let output = git_checked(
        folder,
        [
            "for-each-ref",
            "--format=%(refname)%00%(upstream:track,nobracket)",
        ]
        .into_iter()
        .chain(references.iter().map(String::as_str)),
    )?;
    for row in output.lines() {
        let Some((reference, track)) = row.split_once('\0') else {
            continue;
        };
        let Some(branch) = branches
            .iter_mut()
            .find(|branch| reference.strip_prefix("refs/heads/") == Some(branch.name.as_str()))
        else {
            continue;
        };
        if let Some((ahead, behind)) = distance(track) {
            branch.ahead = Some(ahead);
            branch.behind = Some(behind);
        }
    }
    Ok(())
}

/// Git's `ahead 2, behind 1`, empty when level; `None` when the upstream is
/// gone.
fn distance(track: &str) -> Option<(u64, u64)> {
    let (mut ahead, mut behind) = (0, 0);
    for part in track.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once(' ') {
            Some(("ahead", count)) => ahead = count.parse().ok()?,
            Some(("behind", count)) => behind = count.parse().ok()?,
            _ => return None,
        }
    }
    Some((ahead, behind))
}

/// What `origin` calls its main branch, else the usual names among the local
/// ones.
fn default_branch(folder: &Path, branches: &[VcsBranch]) -> Option<String> {
    git_optional(
        folder,
        ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .flatten()
    .and_then(|main| {
        main.trim()
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned)
    })
    .or_else(|| {
        ["main", "master"]
            .into_iter()
            .find(|name| {
                branches
                    .iter()
                    .any(|branch| branch.remote.is_none() && branch.name == *name)
            })
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        process::{Command, Stdio},
    };

    use super::*;

    /// A repository with a `main` and a `topic` branch that differ in
    /// `shared.txt`, and a remote it was pushed to.
    struct Repository {
        root: PathBuf,
        folder: PathBuf,
    }

    impl Repository {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("pengby-branches-{}", uuid::Uuid::now_v7()));
            let folder = root.join("project");
            fs::create_dir_all(&folder).unwrap();
            let repository = Self { root, folder };
            repository.git(&["init", "--quiet", "--initial-branch=main"]);
            for (key, value) in [
                ("core.autocrlf", "false"),
                ("commit.gpgSign", "false"),
                ("user.email", "test@example.invalid"),
                ("user.name", "Pengby Test"),
            ] {
                repository.git(&["config", key, value]);
            }
            repository.commit("shared.txt", "main\n", "Start");
            repository.git(&["switch", "--quiet", "--create", "topic"]);
            repository.commit("shared.txt", "topic\n", "Change the shared file");
            repository.git(&["switch", "--quiet", "main"]);
            repository
        }

        /// Adds a bare `origin` holding `main` and `feature/one`, the latter
        /// on the remote only.
        fn with_remote(self) -> Self {
            let remote = self.root.join("remote.git");
            let remote = remote.to_str().unwrap().to_owned();
            self.git(&[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                &remote,
            ]);
            self.git(&["remote", "add", "origin", &remote]);
            self.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
            self.git(&["push", "--quiet", "origin", "topic:feature/one"]);
            self.git(&["remote", "set-head", "origin", "main"]);
            self
        }

        fn git(&self, args: &[&str]) {
            let output = Command::new("git")
                .arg("-C")
                .arg(&self.folder)
                .args(args)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.folder.join(file), text).unwrap();
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.folder.join(file)).unwrap()
        }

        fn commit(&self, file: &str, text: &str, message: &str) {
            self.write(file, text);
            self.git(&["add", "--force", file]);
            self.git(&["commit", "--quiet", "--message", message]);
        }

        fn to(&self, branch: &str) -> Result<VcsCheckoutResponse> {
            switch(
                &self.folder,
                &VcsCheckoutRequest {
                    branch: branch.into(),
                    ..VcsCheckoutRequest::default()
                },
            )
        }

        fn new_branch(&self, branch: &str, base: Option<&str>) -> Result<VcsCheckoutResponse> {
            switch(
                &self.folder,
                &VcsCheckoutRequest {
                    branch: branch.into(),
                    create: true,
                    base: base.map(str::to_owned),
                },
            )
        }

        fn current(&self) -> Option<String> {
            git_branch(&self.folder)
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn named<'a>(listing: &'a VcsBranchesResponse, name: &str) -> &'a VcsBranch {
        listing
            .branches
            .iter()
            .find(|branch| branch.name == name)
            .unwrap_or_else(|| panic!("{name} is not listed: {listing:?}"))
    }

    #[test]
    fn a_listing_holds_local_and_remote_branches_and_where_each_stands() {
        let repository = Repository::new().with_remote();
        repository.commit("later.txt", "later\n", "Go ahead of the remote");
        repository.git(&["worktree", "add", "--quiet", "../beside", "topic"]);

        let listing = list(&repository.folder).unwrap();
        assert!(listing.repository && !listing.truncated);
        assert_eq!(listing.current.as_deref(), Some("main"));
        assert_eq!(listing.default_branch.as_deref(), Some("main"));

        let main = named(&listing, "main");
        assert!(main.current && main.remote.is_none() && main.worktree.is_none());
        assert_eq!(main.subject, "Go ahead of the remote");
        assert_eq!(listing.commit.as_ref(), Some(&main.commit));
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (Some(1), Some(0)));
        assert!(main.committed_at.is_some());

        let topic = named(&listing, "topic");
        assert!(!topic.current && topic.upstream.is_none() && topic.ahead.is_none());
        assert!(topic.worktree.as_deref().unwrap().ends_with("beside"));

        let feature = named(&listing, "origin/feature/one");
        assert_eq!(feature.remote.as_deref(), Some("origin"));
        assert!(!feature.current);
        // The remote's own `HEAD` only repeats one of its branches.
        assert!(listing.branches.iter().all(|b| !b.name.ends_with("HEAD")));
        // Dirtiness is the caller's to fill in: not known is not clean.
        assert_eq!(listing.dirty, None);
    }

    #[test]
    fn a_folder_outside_git_and_a_repository_without_commits_are_no_errors() {
        let root = std::env::temp_dir().join(format!("pengby-plain-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        assert_eq!(list(&root).unwrap(), VcsBranchesResponse::default());
        let refused = switch(
            &root,
            &VcsCheckoutRequest {
                branch: "main".into(),
                ..VcsCheckoutRequest::default()
            },
        );
        assert!(matches!(refused, Err(WorkspaceError::Invalid(_))));

        git_checked(&root, ["init", "--quiet", "--initial-branch=first"]).unwrap();
        let listing = list(&root).unwrap();
        assert!(listing.repository && listing.branches.is_empty());
        assert_eq!(listing.current.as_deref(), Some("first"));
        assert_eq!(listing.commit, None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn work_that_does_not_clash_comes_along_and_work_that_does_stays_safe() {
        let repository = Repository::new();
        repository.write("notes.txt", "mine\n");
        let moved = repository.to("topic").unwrap();
        assert_eq!(moved.branch, "topic");
        assert_eq!(moved.previous.as_deref(), Some("main"));
        assert!(!moved.created && moved.warning.is_none());
        assert_eq!(repository.read("shared.txt"), "topic\n");
        assert_eq!(repository.read("notes.txt"), "mine\n");

        // Both an edit and the same edit staged are refused, by file name.
        repository.write("shared.txt", "not committed\n");
        for stage in [false, true] {
            if stage {
                repository.git(&["add", "shared.txt"]);
            }
            let Err(WorkspaceError::Conflict(words)) = repository.to("main") else {
                panic!("an edit would have been lost");
            };
            assert!(words.contains("shared.txt"), "{words}");
            assert!(!words.starts_with("error:"), "{words}");
            assert_eq!(repository.current().as_deref(), Some("topic"));
            assert_eq!(repository.read("shared.txt"), "not committed\n");
        }
    }

    #[test]
    fn a_file_git_ignores_is_not_overwritten_either() {
        let repository = Repository::new();
        repository.git(&["switch", "--quiet", "topic"]);
        repository.commit(".env", "tracked=1\n", "Track the settings");
        repository.git(&["switch", "--quiet", "main"]);
        repository.commit(".gitignore", ".env\n", "Ignore the settings");
        repository.write(".env", "secret=mine\n");

        let Err(WorkspaceError::Conflict(words)) = repository.to("topic") else {
            panic!("the ignored file would have been lost");
        };
        assert!(words.contains(".env"), "{words}");
        assert_eq!(repository.read(".env"), "secret=mine\n");
        assert_eq!(repository.current().as_deref(), Some("main"));
    }

    #[test]
    fn a_new_branch_starts_where_it_is_told_and_never_replaces_one() {
        let repository = Repository::new().with_remote();
        let made = repository.new_branch("fix/one", Some("topic")).unwrap();
        assert!(made.created);
        assert_eq!(repository.read("shared.txt"), "topic\n");

        // From a remote branch it holds that commit and follows nothing.
        repository
            .new_branch("fix/two", Some("origin/feature/one"))
            .unwrap();
        let listing = list(&repository.folder).unwrap();
        assert_eq!(named(&listing, "fix/two").upstream, None);

        // Without a base, from what is checked out.
        let here = repository.new_branch("fix/three", None).unwrap();
        assert_eq!(
            here.commit.as_ref(),
            Some(&named(&listing, "fix/two").commit)
        );

        assert!(matches!(
            repository.new_branch("topic", None),
            Err(WorkspaceError::Conflict(_))
        ));
        for (branch, base) in [
            ("two words", None),
            ("-f", None),
            ("..", None),
            ("ok", Some("nowhere")),
            ("ok", Some("--orphan")),
        ] {
            assert!(
                matches!(
                    repository.new_branch(branch, base),
                    Err(WorkspaceError::Invalid(_) | WorkspaceError::Git(_))
                ),
                "{branch} from {base:?}"
            );
        }
        assert_eq!(repository.current().as_deref(), Some("fix/three"));
    }

    #[test]
    fn a_remote_branch_becomes_a_local_one_that_follows_it() {
        let repository = Repository::new().with_remote();
        let made = repository.to("origin/feature/one").unwrap();
        assert_eq!(made.branch, "feature/one");
        assert!(made.created);
        let listing = list(&repository.folder).unwrap();
        assert_eq!(
            named(&listing, "feature/one").upstream.as_deref(),
            Some("origin/feature/one")
        );

        // The second time it is the branch that is there already.
        repository.to("main").unwrap();
        let again = repository.to("origin/feature/one").unwrap();
        assert!(!again.created);

        // A local branch that only shares the name is not taken for it.
        repository.to("main").unwrap();
        repository.git(&["push", "--quiet", "origin", "topic:topic"]);
        assert!(matches!(
            repository.to("origin/topic"),
            Err(WorkspaceError::Conflict(_))
        ));
        assert!(matches!(
            repository.to("nowhere"),
            Err(WorkspaceError::NotFound(_))
        ));
        assert_eq!(repository.current().as_deref(), Some("main"));
    }

    #[test]
    fn a_branch_another_folder_has_and_a_merge_in_progress_stop_a_switch() {
        let repository = Repository::new();
        repository.git(&["worktree", "add", "--quiet", "../beside", "topic"]);
        assert!(matches!(
            repository.to("topic"),
            Err(WorkspaceError::Conflict(_))
        ));
        repository.git(&["branch", "other"]);
        repository.commit("shared.txt", "again\n", "Change it here as well");
        let merge = Command::new("git")
            .arg("-C")
            .arg(&repository.folder)
            .args(["merge", "topic"])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "the merge was meant to clash");
        assert!(matches!(
            repository.to("other"),
            Err(WorkspaceError::Conflict(_))
        ));
        assert_eq!(repository.current().as_deref(), Some("main"));
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_that_fails_after_the_switch_is_a_warning() {
        use std::os::unix::fs::PermissionsExt as _;

        let repository = Repository::new();
        let hooks = repository.root.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        fs::write(
            &hook,
            "#!/bin/sh\necho dependencies are stale >&2\nexit 3\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        repository.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);

        let moved = repository.to("topic").unwrap();
        assert_eq!(moved.branch, "topic");
        assert_eq!(
            moved.warning.as_deref().map(|w| w.contains("stale")),
            Some(true)
        );
        assert_eq!(repository.current().as_deref(), Some("topic"));
    }

    #[test]
    fn remote_names_and_distances_are_read_as_git_writes_them() {
        let remotes = ["origin".to_owned(), "team".into(), "team/fork".into()];
        let split = |name| split_remote(name, &remotes);
        assert_eq!(split("origin/a/b"), Some(("origin".into(), "a/b".into())));
        assert_eq!(
            split("team/fork/topic"),
            Some(("team/fork".into(), "topic".into()))
        );
        assert_eq!(split("gone/topic"), None);
        assert_eq!(split("origin/"), None);

        assert_eq!(distance(""), Some((0, 0)));
        assert_eq!(distance("ahead 2, behind 1"), Some((2, 1)));
        assert_eq!(distance("behind 7"), Some((0, 7)));
        assert_eq!(distance("gone"), None);
    }
}
