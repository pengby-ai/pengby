import { createEffect, createSignal } from "solid-js";
import { formatNumber, t } from "./i18n";
import type { Item, Thread } from "@haarness/sdk";
import { useApp } from "./state";
import { confirm } from "./ui";
import { lastSentMessage, lastUserMessage, ownChat, unrestoredFiles } from "./conversation-history";
import { shortcutLabel, type SearchEntry } from "./search";
import { CHAT_CHANGED, isCompactionCut, stoppedOnPurpose, watchCompaction } from "./compaction-wait";
import { COMPACTION_WAIT_MS, type CompactionCut } from "../shared";

export const historyCommands = [
  { name: "undo", description: "Undo the last turn and restore its prompt" },
  { name: "redo", description: "Restore the next undone turn" },
  {
    name: "compact",
    description: "Summarize this chat with its model",
  },
];
export function createConversationControls(props: {
  submitting: () => boolean;
  restored: (item?: Item) => void;
  /** Sends a message of the chat again as it was sent, leaving the message
   * box alone. */
  resend: (item: Item) => Promise<unknown>;
  redone: () => void;
  openFind: () => void;
}) {
  const app = useApp();
  const thread = () =>
    app.state.threads.find((item) => item.id === app.state.selected);
  const owner = () => app.state.connection?.id + ":" + app.state.selected;
  const [pending, setPending] = createSignal<string[]>([]);
  const busy = () => pending().includes(owner());
  // A compaction that failed after its chat was left: said in that chat,
  // once it is open again, not in whichever chat is open now.
  const [late, setLate] = createSignal<Record<string, string>>({});
  createEffect(() => {
    const key = owner();
    const said = late()[key];
    if (said === undefined) return;
    setLate(({ [key]: _, ...rest }) => rest);
    app.showError(new Error(said));
  });
  const disabled = (action: string) =>
    !app.state.ready ||
    !ownChat(thread()) ||
    busy() ||
    props.submitting() ||
    app.state.turns.some((turn) => turn.threadId === app.state.selected) ||
    (action === "redo"
      ? !thread()?.revert
      : action === "compact"
        ? !!thread()?.revert || !lastUserMessage(app.state.items)
        : !lastUserMessage(app.state.items, thread()?.revert?.sequence));
  /** Undoes, redoes or compacts. An undo hands the message it took back to
   * `taken`, by default into the message box. */
  async function invoke(action: string, taken?: (item?: Item) => Promise<unknown>) {
    if (disabled(action))
      throw Error(
        action === "compact" && thread()?.revert
          ? "Redo or continue the chat before compacting."
          : "This chat action is unavailable while work is running or there is no eligible history.",
      );
    const id = app.state.selected;
    const connection = app.state.connection?.id;
    if (!connection) throw new Error("Open project first");
    const key = owner();
    // An engine that cannot step back forgets the chat with the turn: said
    // before, since Redo brings the messages back and not its session.
    if (action === "undo" && !app.capabilitiesForThread(thread()).rollbackConversation) {
      const engine = app.engineForThread(thread())?.name ?? thread()?.provider ?? "";
      const agreed = await confirm(
        t("Undo the last turn?"),
        t("Restores your files and starts a fresh {engine} session on your next message.", { engine }),
        { submit: t("Undo last turn") },
      );
      if (!agreed || owner() !== key || disabled(action)) return;
    }
    const before = [...app.state.items];
    const started = Date.now();
    const compaction =
      action === "compact"
        ? watchCompaction(connection, id, app.state.connection?.info.serverInstanceId)
        : undefined;
    setPending((values) => [...values, key]);
    try {
      const value = await window.haarness.api<Thread | Item | CompactionCut>(
        connection,
        action === "undo"
          ? "revertThread"
          : action === "redo"
            ? "unrevertThread"
            : "compact",
        action === "redo" ? [id] : [id, {}],
      );
      // Cut on its way through a relay (or another compaction is under
      // way): the server goes on, and the chat stays compacting until the
      // summary lands.
      if (compaction && isCompactionCut(value))
        try {
          await compaction.until(started + COMPACTION_WAIT_MS, value.compactionCut, t(CHAT_CHANGED));
        } catch (error) {
          if (owner() === key) throw error;
          setLate((values) => ({ ...values, [key]: (error as Error).message }));
          return;
        }
      if (owner() !== key) return;
      await app.refresh();
      if (owner() !== key) return;
      if (action === "undo") {
        const boundary = (value as Thread).revert?.sequence ?? -1;
        const undone = before.find(
          (item) =>
            item.sequence > boundary &&
            item.data.type === "user_message" &&
            !item.data.synthetic,
        );
        if (taken) await taken(undone);
        else props.restored(undone);
      } else if (action === "redo") props.redone();
      // A file left for its size is not as the checkpoint has it: said with
      // the undo or redo, not only under its notice. A redo short of its
      // last may have just changed it, to where the last one takes it, so
      // it says only that the file was not restored.
      const left =
        action === "compact" ? 0 : unrestoredFiles(value as Thread).large.length;
      const [one, many] =
        action === "redo"
          ? ["1 file wasn't restored", "{count} files weren't restored"]
          : ["1 file left as it was", "{count} files left as they were"];
      const leftNote =
        left === 0
          ? ""
          : " · " + (left === 1 ? t(one) : t(many, { count: formatNumber(left) }));
      // Sent again at once, the turn is not left undone: only a file that
      // stayed as it was is worth a word.
      if (taken) {
        if (leftNote) app.notify(leftNote.slice(3));
        return;
      }
      app.notify(
        action === "compact"
          ? t("Chat compacted")
          : action === "undo"
            ? t("Last turn undone") + leftNote
            : t("Turn restored") + leftNote,
      );
    } catch (error) {
      // Stop, as the person asked: nothing failed.
      if (action === "compact" && stoppedOnPurpose(error)) return;
      throw error;
    } finally {
      compaction?.stop();
      setPending((values) => values.filter((value) => value !== key));
    }
  }
  const offered = () =>
    historyCommands.filter((command) => command.name !== "compact" || app.capabilitiesForThread(thread()).compact);
  app.registerSearch("conversation-history", (): SearchEntry[] =>
    !thread()
      ? []
      : [
          {
            key: "conversation:find",
            group: "Chat actions",
            name: t("Find in chat"),
            icon: "search",
            hint: shortcutLabel("Mod+F", app.state.platform),
            action: props.openFind,
          },
          ...(!thread()?.isSubagent
            ? offered().map((command) => ({
                key: "conversation:" + command.name,
                group: "Chat actions",
                name:
                  command.name === "undo"
                    ? t("Undo last turn")
                    : command.name === "redo"
                      ? t("Redo turn")
                      : t("Compact chat"),
                detail: t(command.description),
                keywords: "/" + command.name,
                icon: (command.name === "undo"
                  ? "undo"
                  : command.name === "redo"
                    ? "redo"
                    : "shrink") as SearchEntry["icon"],
                disabled: disabled(command.name),
                action: () => app.run(() => invoke(command.name)),
              }))
            : []),
        ],
  );
  /** Whether Undo has no checkpoints here: a folder that is not a repository
   * and has not turned them on. */
  const noCheckpoints = (error: unknown) =>
    /snapshots are disabled/i.test(error instanceof Error ? error.message : String(error));
  /** A safety stop's Edit and resend: Undo takes the stopped turn back and puts
   * its message in the box. Where Undo has no checkpoints the message comes
   * back all the same, and the turn stays in view: later requests leave it out
   * anyway. */
  async function editStopped() {
    const message = lastUserMessage(app.state.items, thread()?.revert?.sequence);
    try {
      await invoke("undo");
    } catch (error) {
      if (!noCheckpoints(error)) throw error;
      props.restored(message);
    }
  }
  const [resending, setResending] = createSignal<string[]>([]);
  /** Edit & resend, on the latest message sent: Undo takes it back, with what
   * came of it, and puts it in the box. Where Undo has no checkpoints it
   * comes back all the same, and what came of it stays, which is said. */
  async function editLast() {
    const message = lastSentMessage(app.state.items, thread()?.revert?.sequence);
    try {
      await invoke("undo");
    } catch (error) {
      if (!noCheckpoints(error)) throw error;
      props.restored(message);
      app.notify(t("Undo is off in this folder, so the earlier turn stays"));
    }
  }
  /** Retry, on the latest message sent: Undo takes it back, with what came of
   * it, and it is sent again just as it was. The message box keeps what it
   * holds, unless sending fails: the message is then put there, not lost. */
  async function retry() {
    const message = lastSentMessage(app.state.items, thread()?.revert?.sequence);
    if (!message) return;
    const key = owner();
    const again = async (item: Item | undefined) => {
      const sent = item ?? message;
      try {
        await props.resend(sent);
      } catch (error) {
        if (owner() === key) props.restored(sent);
        throw error;
      }
    };
    setResending((values) => [...values, key]);
    try {
      await invoke("undo", again);
    } catch (error) {
      if (!noCheckpoints(error)) throw error;
      if (owner() !== key) return;
      await again(message);
      app.notify(t("Undo is off in this folder, so the earlier turn stays"));
    } finally {
      setResending((values) => values.filter((value) => value !== key));
    }
  }
  return {
    busy,
    disabled,
    invoke,
    editStopped,
    editLast,
    retry,
    /** The chat's last message is on its way again: its turn is undone only
     * until it has gone. */
    resending: () => resending().includes(owner()),
  };
}
