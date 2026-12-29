import type { EngineAuthMethod, EngineInfo, PtyInfo } from "@haarness/sdk";
import { createSignal } from "solid-js";
import { splitArguments } from "./engines";
import type { useApp } from "./state";
import { terminalKeyboard } from "./terminal-focus";
import { shownOutput } from "./terminal-stream";

/** A terminal something other than the panel opened, for the panel to show
 * as soon as it lists it. */
const [wanted, setWanted] = createSignal<{ connection: string; id: string }>();
export const wantedTerminal = wanted;
export const terminalShown = () => setWanted(undefined);

/** The command an engine's sign-in runs, when it is one for a terminal. */
export const terminalSignIn = (engine: EngineInfo): EngineAuthMethod | undefined =>
  engine.authMethods?.find((method) => method.kind === "terminal" && !!method.command);

/**
 * What to start for an engine's sign-in. The engine's own command signs in
 * the account its program finds by itself, and it is started from where
 * Pengby found it, which a shell may not know. An entry with a folder of its
 * own is another account: Pengby's program knows how to point the engine at it.
 */
export function signInCommand(engine: EngineInfo, method: EngineAuthMethod, pengby: string) {
  if (engine.configDir) return { command: pengby, args: ["engines", "login", engine.id] };
  const [program, ...args] = splitArguments(method.command ?? "");
  return { command: engine.binary || program, args };
}

/** Opens a terminal on the engine's sign-in and brings the panel up. */
export async function signInInTerminal(app: ReturnType<typeof useApp>, engine: EngineInfo) {
  const connection = app.state.connection;
  const method = terminalSignIn(engine);
  if (!connection || !method) return;
  const pengby = connection.remote || !engine.configDir ? "pengby" : await window.haarness.program();
  const folder = app.chatFolder();
  // The person asked for it: it takes the keyboard once it connects.
  terminalKeyboard.starting();
  try {
    const terminal = await window.haarness.api<PtyInfo>(connection.id, "createPty", [
      {
        ...signInCommand(engine, method, pengby),
        title: engine.name,
        cols: 100,
        rows: 20,
        ...(folder ? { directory: folder } : {}),
      },
    ]);
    terminalKeyboard.started(terminal.id);
    shownOutput.started(connection.id + ":" + terminal.id);
    setWanted({ connection: connection.id, id: terminal.id });
  } finally {
    terminalKeyboard.started();
  }
  if (app.state.connection?.id !== connection.id) return;
  if (await app.closeSettings()) app.set("terminal", true);
}
