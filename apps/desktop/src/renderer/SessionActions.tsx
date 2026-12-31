import { t } from "./i18n";
import type { Thread } from "@haarness/sdk";
import { useApp } from "./state";
import { ask, Button } from "./ui";
import { MenuButton } from "./MenuButton";
import { chatTitle, editableTitle } from "./chat-title";
import { sessionKey } from "../projects";
import { pinChat } from "./chat-pins";

export function SessionActions(props: {
  thread: Thread;
  connectionId?: string;
  label?: string;
  archiveOnly?: boolean;
}) {
  const app = useApp();
  const action = (name: string) =>
    app.run(async () => {
      // Read once, before anything is waited for: an archived chat's row is
      // gone by the time the server has answered.
      const { thread, connectionId } = props;
      if (props.archiveOnly && connectionId) {
        await window.haarness.api(connectionId, "updateThread", [
          thread.id,
          { archived: name === "Archive" },
        ]);
        if (app.state.connection?.id === connectionId)
          await app.refresh();
        return;
      }
      if (connectionId && !(await app.activateProject(connectionId)))
        return;
      if (name === "Rename") {
        await renameSession(app, thread);
        return;
      } else if (name === "Fork") {
        const fork = await app.api<Thread>("forkThread", thread.id, {});
        await app.refresh();
        await app.choose(fork.id);
      } else if (name === "Archive" || name === "Unarchive") {
        await app.api("updateThread", thread.id, {
          archived: name === "Archive",
        });
      }
      await app.refresh();
    });
  if (props.archiveOnly)
    return (
      <Button
        icon={props.thread.archived ? "restore" : "archive"}
        size="sm"
        label={
          t(props.thread.archived ? "Restore chat {title}" : "Archive chat {title}", { title: chatTitle(props.thread.title) })
        }
        onClick={() =>
          void action(props.thread.archived ? "Unarchive" : "Archive")
        }
      />
    );
  return (
    <MenuButton
        icon="more"
        label={props.label ?? t("Chat actions")}
        items={[
          ...(props.thread.id === app.state.selected &&
          (!props.connectionId ||
            props.connectionId === app.state.connection?.id)
            ? app
                .searchCommands()
                .filter((entry) => entry.key.startsWith("conversation:"))
                // The side chat leads, as it does in the header's menu elsewhere.
                .sort((a, b) => Number(b.key === "conversation:side-chat") - Number(a.key === "conversation:side-chat"))
                .map((entry) => ({
                  label: entry.name,
                  icon: entry.icon,
                  disabled: entry.disabled,
                  run: () => {
                    void entry.action();
                  },
                }))
            : []),
          {
            label: props.thread.pinned ? t("Unpin") : t("Pin"),
            icon: props.thread.pinned ? "unpin" : "pin",
            run: () =>
              void app.run(async () => {
                const connection = props.connectionId ?? app.state.connection?.id;
                if (connection) await pinChat(app, connection, props.thread, !props.thread.pinned);
              }),
          },
          {
            label: t("Mark as unread"),
            icon: "unread",
            run: () =>
              void app.run(async () => {
                const connection = props.connectionId ?? app.state.connection?.id;
                if (connection) await app.markUnread(sessionKey(connection, props.thread.id));
              }),
          },
          { label: t("Rename"), icon: "edit", run: () => void action("Rename") },
          { label: t("Fork"), icon: "fork", run: () => void action("Fork") },
          {
            label: props.thread.archived ? t("Unarchive") : t("Archive"),
            icon: props.thread.archived ? "restore" : "archive",
            run: () =>
              void action(props.thread.archived ? "Unarchive" : "Archive"),
          },
      ]}
    />
  );
}

export async function renameSession(
  app: ReturnType<typeof useApp>,
  thread: Thread,
  /** Its project, when that need not be the open one. */
  connection = app.state.connection?.id,
) {
  if (!connection) return;
  const input = await ask(
    t("Rename chat"),
    [
      {
        name: "title",
        label: t("Title"),
        // Never the server's placeholder title ("New chat", or "New thread"
        // from an older server).
        value: editableTitle(thread.title),
        placeholder: t("Untitled chat"),
        required: true,
      },
    ],
    {
      // `required` accepts spaces, which would leave a blank row and header.
      onSubmit: async ({ title }) => {
        if (!title.trim()) throw new Error(t("Enter a title."));
        await window.haarness.api(connection, "updateThread", [thread.id, { title: title.trim() }]);
      },
    },
  );
  if (!input) return;
  await app.refresh();
}
