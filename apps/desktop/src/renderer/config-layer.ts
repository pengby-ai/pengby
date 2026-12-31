import { readConfig } from "./config-rules";

/** Whose settings: the person's, for every project, or this project's. */
export type ConfigScope = "global" | "project";
type Native = <V>(input: Record<string, unknown>) => Promise<V>;
interface ConfigText {
  id: string;
  path: string;
  text: string;
  revision: string;
}
export interface ConfigLayer {
  /** The file a change is written to. */
  path: string;
  config: Record<string, unknown>;
  /** Files read as well, and only edited by hand: an older `config.toml`,
   * and the ones in a project's `.pengby` folder that speak of the key. */
  others: string[];
  /** What those in the `.pengby` folder say. It goes over `config`. */
  above: Record<string, unknown>;
}

/** Reads a file of the open project; undefined when there is none. */
export type ReadProjectFile = (path: string) => Promise<string | undefined>;
export const projectFiles =
  (connection: string): ReadProjectFile =>
  (path) =>
    window.haarness.files<{ content: string }>(connection, "read", { path }).then(
      (file) => file.content,
      () => undefined,
    );

/**
 * A scope's configuration as far as `key` goes. `pengby.json` and
 * `pengby.jsonc` may both be there: what the first says of a key counts, so
 * it is read, and changed, where it stands.
 */
async function open(native: Native, scope: ConfigScope, key: string) {
  const { files } = await native<{ files: { id: string; path: string; exists: boolean }[] }>({ action: "configuration" });
  const known = (kind: string) => files.find((file) => file.id === `${scope}-${kind}`);
  const read = async (kind: string) =>
    known(kind)?.exists || kind === "json"
      ? native<ConfigText>({ action: "read_configuration", id: `${scope}-${kind}` })
      : undefined;
  const [json, jsonc] = await Promise.all([read("json"), read("jsonc")]);
  const holds = (file: ConfigText | undefined) => !!file && key in readConfig(file.text);
  const file = holds(json) ? json! : holds(jsonc) ? jsonc! : known("json")?.exists || !jsonc ? json! : jsonc;
  const toml = known("toml");
  return { file, older: toml?.exists ? toml.path : undefined };
}

/** The project's `.pengby/pengby.json`, or the `.jsonc` beside it, where it says something of `key`. */
async function inFolder(read: ReadProjectFile, key: string) {
  for (const path of [".pengby/pengby.json", ".pengby/pengby.jsonc"]) {
    const text = await read(path);
    if (text === undefined) continue;
    try {
      const config = readConfig(text);
      if (key in config) return { path, config };
    } catch {
      // The server leaves out a file it cannot read, too.
    }
  }
  return undefined;
}

export async function readLayer(native: Native, scope: ConfigScope, key: string, read?: ReadProjectFile): Promise<ConfigLayer> {
  const [{ file, older }, folder] = await Promise.all([open(native, scope, key), read && inFolder(read, key)]);
  return {
    path: file.path,
    config: readConfig(file.text),
    others: [older, folder?.path].filter((path) => path !== undefined),
    above: folder?.config ?? {},
  };
}

/** Runs one change after the other, so none is lost to a click made while the one before is saved. */
export function inTurn() {
  let last: Promise<unknown> = Promise.resolve();
  return <V>(work: () => Promise<V>): Promise<V> => {
    const next = last.then(work);
    last = next.catch(() => {});
    return next;
  };
}

/** Changes a scope's configuration; one saved elsewhere in the meantime is read again, once, and the change made to that. */
export async function changeLayer(
  native: Native,
  scope: ConfigScope,
  key: string,
  change: (text: string) => string,
): Promise<Pick<ConfigLayer, "path" | "config">> {
  for (let tries = 0; ; tries++) {
    const { file } = await open(native, scope, key);
    const text = change(file.text);
    if (text !== file.text)
      try {
        await native({ action: "write_configuration", id: file.id, text, revision: file.revision });
      } catch (error) {
        if (tries === 0 && /changed outside/i.test(String(error))) continue;
        throw error;
      }
    return { path: file.path, config: readConfig(text) };
  }
}
