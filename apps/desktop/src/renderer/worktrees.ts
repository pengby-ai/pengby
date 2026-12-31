import type {
  WorkspaceBranchResponse,
  WorkspaceOperationResponse,
  WorkspaceRefsResponse,
  WorkspaceRemoveRequest,
} from "@haarness/sdk";
import { createSignal } from "solid-js";
import type { useApp } from "./state";
import { ask, confirm } from "./ui";
import { t } from "./i18n";
import { primaryLocation, type DesktopProject } from "../projects";
import type { Connection, Recent } from "../shared";
import { WORKTREE_BRANCH, branchNote, lossWarning, offeredBranch, removalRequest } from "./worktree-branch";

export async function createWorktree(
  app: ReturnType<typeof useApp>,
  location?: string,
) {
  const origin = app.project()?.id;
  const connection = location
    ? await app.projectConnection(location)
    : app.state.connection;
  if (!connection || connection.remote) return false;
  const api = <T>(method: string, ...args: unknown[]) =>
    window.haarness.api<T>(connection.id, method, args);
  // The dialog opens at once. The list of bases fills in when the server
  // answers; a submit before then simply takes the server's default base,
  // which is the same branch the list would have preselected.
  const [bases, setBases] = createSignal<{ reference: string; label: string }[]>([]);
  void api<WorkspaceRefsResponse>("workspaceRefs")
    .then((refs) =>
      setBases(
        [...new Set([refs.defaultRef, ...refs.refs.map((ref) => ref.reference)])].map(
          (reference) => ({
            reference,
            label: reference.startsWith("refs/heads/")
              ? reference.slice(11)
              : reference.startsWith("refs/remotes/")
                ? "Remote: " + reference.slice(13)
                : reference.startsWith("refs/tags/")
                  ? "Tag: " + reference.slice(10)
                  : "Commit: " + reference.slice(0, 10),
          }),
        ),
      ),
    )
    .catch(() => setBases([]));
  const input = await ask(
    t("New worktree"),
    [
      {
        name: "name",
        label: t("Name"),
        placeholder: t("Feature or task name"),
        required: true,
      },
      {
        name: "fromRef",
        label: t("Start from"),
        type: "select",
        options: () => bases().map((base) => base.label),
      },
      {
        name: "branch",
        label: t("Branch name (optional)"),
        placeholder: t("Generated from the name"),
      },
    ],
    {
      description: t("Create a separate checkout for this project."),
      submit: t("Create worktree"),
    },
  );
  if (!input) return false;
  input.fromRef =
    bases().find((base) => base.label === input.fromRef)?.reference ?? "";
  const created = await api<WorkspaceOperationResponse>(
    "createWorkspace",
    Object.fromEntries(Object.entries(input).filter(([, value]) => value)),
  );
  await app.refreshProjects();
  // Creation belongs to the project captured when its menu was opened.
  // Background navigation must not redirect this operation into another repo.
  if (app.project()?.id !== origin) return false;
  return app.connect(
    { workspace: created.workspace.path, trust: connection.trust },
    true,
  );
}

// Always execute checkout management through its project's root connection.
// A sidebar menu can belong to a project other than the current conversation.
async function rootConnection(
  app: ReturnType<typeof useApp>,
  project: DesktopProject,
) {
  const root = primaryLocation(project);
  if (root.remote || root.workspace !== project.root)
    throw new Error(t("Open the project's root folder to manage its worktrees."));
  const connection = await app.projectConnection(root.id);
  if (!connection) throw new Error(t("The project is unavailable."));
  return connection;
}

export async function resetWorktree(
  app: ReturnType<typeof useApp>,
  project: DesktopProject,
  location: Recent,
) {
  // Read once: the list it came from can be told anew while this waits.
  const { checkout } = location;
  if (!checkout?.managed) return;
  const connection = await rootConnection(app, project);
  const input = await ask(
    t("Reset worktree"),
    [
      { name: "toRef", label: t("Target ref (optional)") },
      {
        name: "discard",
        label: t("Uncommitted changes"),
        type: "select",
        options: [
          "Keep (refuse reset if dirty)",
          "Discard tracked changes",
          "Discard tracked and untracked changes",
        ],
      },
    ],
    {
      description: t("Reset “{name}”. Finish its tasks and close its running tools first.", {
        name: checkout.name,
      }),
      submit: t("Reset worktree"),
    },
  );
  if (!input) return;
  if (
    app.state.connection?.id === location.id &&
    !(await app.canLeaveWorkspace())
  )
    return;
  await window.haarness.api(connection.id, "resetWorkspace", [
    checkout.id,
    {
      confirm: true,
      discardChanges: input.discard.startsWith("Discard"),
      removeUntracked:
        input.discard === "Discard tracked and untracked changes",
      ...(input.toRef ? { toRef: input.toRef } : {}),
    },
  ]);
  await app.refreshProjects();
  app.set("catalogVersion", (value) => value + 1);
  app.notify(t("Worktree reset."));
}

export async function removeWorktree(
  app: ReturnType<typeof useApp>,
  project: DesktopProject,
  location: Recent,
) {
  const { checkout } = location;
  if (!checkout?.managed) return;
  // Before asking: a worktree the root cannot manage says so at once.
  const connection = await rootConnection(app, project);
  const branch = checkout.exists
    ? await deletableBranch(connection, checkout.id)
    : null;
  const input = await ask(
    t("Remove worktree?"),
    branch
      ? [
          {
            name: "deleteBranch",
            type: "checkbox",
            label: t("Also delete branch “{name}”", { name: branch.name }),
            checked: !branch.unmerged,
            note: t(...branchNote(branch)),
          },
        ]
      : [],
    {
      description: checkout.exists
        ? t("Remove “{name}”. Dirty worktrees and running tasks are protected.", { name: checkout.name })
        : t("Remove the missing checkout's registration. Chat history is retained."),
      submit: t("Remove worktree"),
      danger: true,
    },
  );
  if (!input) return;
  const picked = input.deleteBranch ? branch : null;
  // Losing commits is a question of its own, whatever the box said.
  if (
    picked?.unmerged &&
    !(await confirm(t("Delete the unmerged branch too?"), t(...lossWarning(picked)), {
      submit: t("Remove both"),
      danger: true,
    }))
  )
    return;
  const dropped = await dropWorktree(app, project, location, removalRequest(picked, true));
  if (!dropped) return;
  app.notify(
    dropped === "kept"
      ? t("Worktree forgotten. Its folder no longer links to its repository, so it was left on disk.")
      : !picked
        ? t("Worktree removed.")
        : dropped === "branch-kept"
          ? t("Worktree removed. Branch “{name}” was kept.", { name: picked.name })
          : t("Worktree and branch “{name}” removed.", { name: picked.name }),
  );
}

/** The branch that can go with the worktree. None when the server cannot
 * tell: the worktree is then removed as before, and its branch stays. */
async function deletableBranch(connection: Connection, worktree: string) {
  if (!connection.info.capabilities.includes(WORKTREE_BRANCH)) return null;
  return window.haarness
    .api<WorkspaceBranchResponse>(connection.id, "workspaceBranch", [worktree])
    .then(offeredBranch)
    .catch(() => null);
}

/**
 * Removes a worktree without asking: the folder and its registration, or
 * only the registration of one whose folder is gone. The server keeps a
 * worktree with local changes or a running server and says why. A worktree
 * whose link to its repository broke is only forgotten, its folder left
 * where it is ("kept"). Its branch stays unless the `request` asks to delete
 * it, and "branch-kept" says that it stayed all the same: it got commits no
 * other branch has. False when Desktop could not switch away from the
 * worktree first.
 */
export async function dropWorktree(
  app: ReturnType<typeof useApp>,
  project: DesktopProject,
  location: Recent,
  request: WorkspaceRemoveRequest = { confirm: true },
): Promise<false | "removed" | "kept" | "branch-kept"> {
  const { checkout } = location;
  if (!checkout?.managed) return false;
  const connection = await rootConnection(app, project);
  if (
    app.state.connection?.id === location.id &&
    !(await app.activateProject(connection.id))
  )
    return false;
  const response = await window.haarness.api<WorkspaceOperationResponse | undefined>(
    connection.id,
    checkout.exists ? "removeWorkspace" : "cleanupWorkspace",
    [checkout.id, checkout.exists ? request : { confirm: true }],
  );
  await window.haarness.forget(location.id);
  await app.refreshProjects();
  // The server answers with the folder as it left it.
  if (response?.workspace?.exists) return "kept";
  return request.deleteBranch && response?.workspace?.branch ? "branch-kept" : "removed";
}
