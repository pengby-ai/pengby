use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The server lists the project folder's branches (`GET /v1/vcs/branches`)
/// and switches between them (`POST /v1/vcs/checkout`).
pub const VCS_BRANCHES_CAPABILITY: &str = "vcs-branches.v1";

/// The most branches of each kind, local and remote, one listing holds: the
/// ones with the newest commits.
pub const VCS_BRANCHES_LIMIT: usize = 1_000;

/// One branch of the project folder's repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsBranch {
    /// `topic` for a local branch, `origin/topic` for a remote one: what a
    /// checkout takes as `branch` or `base`.
    pub name: String,
    /// The remote it was last seen on; none for a local branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The project folder is on this branch.
    pub current: bool,
    /// The commit it points at.
    pub commit: String,
    /// The first line of that commit's message.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_at: Option<DateTime<Utc>>,
    /// The remote branch a local one follows (`origin/topic`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Commits the branch has and its upstream does not, as of the last
    /// fetch. Absent without an upstream, or when the upstream is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
    /// Commits its upstream has and the branch does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u64>,
    /// Another folder that has this branch checked out. Git keeps a branch
    /// in one folder at a time, so this one cannot switch to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

/// The project folder's branches and whether it holds uncommitted work.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsBranchesResponse {
    /// The folder is in a Git repository. Everything else is empty when it
    /// is not.
    pub repository: bool,
    /// The branch the folder is on, also one with no commit yet. None when
    /// a commit is checked out by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// The commit checked out; none before the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The branch the repository is built around, when it can be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    /// Whether anything is changed, staged or untracked. Absent when Git did
    /// not say in time (a very large folder), which is not the same as clean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    /// Tracked files with changes.
    #[serde(default)]
    pub changed_files: u64,
    /// New files and folders Git does not track yet.
    #[serde(default)]
    pub untracked_files: u64,
    /// Local branches, then remote ones, each with the newest commit first.
    pub branches: Vec<VcsBranch>,
    /// There are more branches than the list holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The remotes are being asked for news. The list is what was known
    /// before; ask again for what comes of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fetching: bool,
    /// Why the last fetch this server ran brought nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
}

/// Puts the project folder on another branch.
///
/// Uncommitted work is never overwritten. Changes that do not touch what
/// differs between the branches come along, as they do with Git itself; when
/// one would be lost, ignored files included, nothing is switched and the
/// answer is a conflict that names the files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsCheckoutRequest {
    /// The branch to switch to. A remote one (`origin/topic`) gets a local
    /// branch of its name that follows it, unless there already is one.
    pub branch: String,
    /// Make `branch`, which must not exist yet, and switch to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create: bool,
    /// The branch, tag or commit a created branch starts from; the commit
    /// checked out now when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// Where the project folder is after a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsCheckoutResponse {
    /// The local branch the folder is on now.
    pub branch: String,
    /// Its commit; none on a branch with no commit yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The branch it was on before; none when a commit was checked out by
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The checkout made the local branch.
    pub created: bool,
    /// The branch was switched, but a hook of the repository then failed:
    /// what it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_checkout_needs_only_the_branch() {
        let request: VcsCheckoutRequest =
            serde_json::from_value(json!({"branch": "topic"})).unwrap();
        assert!(!request.create && request.base.is_none());
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"branch": "topic"})
        );
    }

    #[test]
    fn an_unknown_state_is_not_reported_as_clean() {
        let listing = VcsBranchesResponse {
            repository: true,
            ..VcsBranchesResponse::default()
        };
        let listing = serde_json::to_value(listing).unwrap();
        assert!(listing.get("dirty").is_none());
        assert_eq!(listing["branches"], json!([]));
    }
}
