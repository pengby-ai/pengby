//! The Git worktrees team members work in: the project's managed worktrees,
//! listed with those the person makes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use haarness_core::{CoreError, CoreResult, TeamWorktree, TeamWorktrees};
use haarness_protocol::{WorkspaceCreateRequest, WorkspaceInfo, WorkspaceRemoveRequest};
use haarness_workspaces::WorkspaceManager;

use crate::api::workspace_api_error;

pub struct ManagedTeamWorktrees {
    manager: Arc<WorkspaceManager>,
    /// The workspace the server runs in, whose project the worktrees are of.
    workspace: String,
}

impl ManagedTeamWorktrees {
    #[must_use]
    pub fn new(manager: Arc<WorkspaceManager>, workspace: String) -> Self {
        Self { manager, workspace }
    }

    /// The managed worktree at `path`, of this project.
    fn at(&self, path: &str) -> CoreResult<WorkspaceInfo> {
        let found = self
            .manager
            .find_by_path(Path::new(path))
            .map_err(workspace_api_error)?
            .filter(|found| found.managed);
        let own = self
            .manager
            .project_for_workspace(&self.workspace)
            .map_err(workspace_api_error)?;
        found
            .filter(|found| found.project_id == own.id)
            .ok_or_else(|| {
                CoreError::Conflict(format!(
                    "The worktree {path} this chat worked in is gone, so it cannot go on there."
                ))
            })
    }
}

/// What `git` prints in `folder`, when it succeeds.
fn git(folder: &Path, arguments: &[&str]) -> CoreResult<String> {
    let mut command = Command::new("git");
    let output = haarness_protocol::process::without_window(&mut command)
        .arg("-C")
        .arg(folder)
        .args(arguments)
        .output()
        .map_err(|error| CoreError::Tool(format!("Git could not be run: {error}")))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(CoreError::Tool(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

fn changed(path: &str) -> bool {
    git(Path::new(path), &["status", "--porcelain"]).is_ok_and(|status| !status.is_empty())
}

impl TeamWorktrees for ManagedTeamWorktrees {
    fn create(&self, from: &Path, name: &str, branch: &str) -> CoreResult<TeamWorktree> {
        // Where the coordinator is now, which may be another worktree or
        // another branch than the project's main folder is on.
        let base = git(from, &["rev-parse", "--verify", "HEAD^{commit}"]).map_err(|_| {
            CoreError::Invalid(
                "A worktree needs a Git repository with a commit, which this folder is not: use workspace \"inherit\"."
                    .into(),
            )
        })?;
        let base = base.trim().to_owned();
        let uncommitted = git(from, &["status", "--porcelain", "--no-renames"])?
            .lines()
            .count();
        let made = self
            .manager
            .create_worktree(
                &self.workspace,
                &WorkspaceCreateRequest {
                    name: name.to_owned(),
                    from_ref: Some(base.clone()),
                    branch: Some(branch.to_owned()),
                    path: None,
                },
            )
            .map_err(workspace_api_error)?
            .workspace;
        Ok(TeamWorktree {
            path: made.path,
            branch: made.branch.unwrap_or_else(|| branch.to_owned()),
            base: base.chars().take(10).collect(),
            uncommitted,
        })
    }

    fn open(&self, path: &str) -> CoreResult<PathBuf> {
        let found = self.at(path)?;
        self.manager
            .open_workspace(&found.id)
            .map(|opened| PathBuf::from(opened.path))
            .map_err(workspace_api_error)
    }

    fn remove_if_spent(&self, path: &str) -> CoreResult<Result<(), String>> {
        let found = self.at(path)?;
        let branch = self
            .manager
            .worktree_branch(&found.id)
            .map_err(workspace_api_error)?;
        if branch.unmerged_commits > 0 {
            let commits = if branch.unmerged_commits == 1 {
                "a commit".to_owned()
            } else {
                format!("{} commits", branch.unmerged_commits)
            };
            return Ok(Err(format!("its branch has {commits} no other branch has")));
        }
        let request = WorkspaceRemoveRequest {
            confirm: true,
            discard_changes: false,
            delete_branch: true,
            force_delete_branch: false,
        };
        match self.manager.remove_worktree(&found.id, &request) {
            Ok(_) => Ok(Ok(())),
            Err(haarness_workspaces::WorkspaceError::Conflict(_)) if changed(path) => {
                Ok(Err("it has uncommitted changes".into()))
            }
            Err(haarness_workspaces::WorkspaceError::Conflict(reason)) => Ok(Err(reason)),
            Err(error) => Err(workspace_api_error(error)),
        }
    }
}
