export interface McpPair {
  key: string;
  value: string;
  /** Keep the value in the system's keychain and write only a reference. */
  vault?: boolean;
  /** The name of a saved row whose value is hidden: left empty, the value
   * stays as it is. */
  saved?: string;
  /** The words of the command line a saved row stands for. */
  argv?: string[];
}

/** How Pengby shows a saved secret, and takes it back to mean "unchanged". */
export const HIDDEN = "<redacted>";

export interface McpDraft {
  name: string;
  type: "local" | "remote";
  scope: "global" | "local";
  enabled: boolean;
  command: string;
  args: McpPair[];
  environment: McpPair[];
  url: string;
  headers: McpPair[];
  oauth: "auto" | "enabled" | "disabled";
  oauthClientId: string;
  oauthScopes: string;
  /** The folder a local server runs in. */
  cwd: string;
  /** Limits in seconds, as typed; empty is Pengby's own limit. */
  startLimit: string;
  callLimit: string;
}

export function newMcpDraft(): McpDraft {
  return {
    name: "",
    type: "local",
    scope: "global",
    enabled: true,
    command: "",
    args: [],
    environment: [],
    url: "",
    headers: [],
    oauth: "auto",
    oauthClientId: "",
    oauthScopes: "",
    cwd: "",
    startLimit: "",
    callLimit: "",
  };
}

/** A server's settings as Pengby reports them, its secrets hidden. */
export interface SavedMcpServer {
  name: string;
  scope: "global" | "local" | "system";
  config: {
    command?: string | null;
    args?: string[];
    env?: Record<string, string>;
    cwd?: string | null;
    url?: string | null;
    headers?: Record<string, string>;
    headersHelper?: string | null;
    timeoutMs?: number | null;
    startupTimeoutMs?: number | null;
    executionTimeoutMs?: number | null;
    oauth?: boolean | null;
    oauthClientId?: string | null;
    oauthScopes?: string[];
    enabled?: boolean;
  };
}

/** Milliseconds as the seconds a person reads and types. */
export const seconds = (ms?: number | null) => (ms ? String(ms / 1000) : "");

/** Saved arguments as rows: a `--flag` beside the value after it. The words
 * and their order stay as saved, whichever way they are paired. */
function argumentRows(args: string[]) {
  const rows: McpPair[] = [];
  for (let index = 0; index < args.length; index++) {
    const key = args[index];
    const value = args[index + 1];
    const paired =
      value === HIDDEN || (/^--[^=]+$/.test(key) && value !== undefined && !value.startsWith("-"));
    if (!paired) {
      rows.push({ key, value: "", argv: [key] });
      continue;
    }
    rows.push(
      value === HIDDEN
        ? { key, value: "", saved: key, argv: [key, value] }
        : { key, value, argv: [key, value] },
    );
    index++;
  }
  return rows;
}

const savedRows = (values: Record<string, string> = {}): McpPair[] =>
  Object.entries(values).map(([key, value]) =>
    value === HIDDEN ? { key, value: "", saved: key } : { key, value },
  );

/** The form filled in with a server that is set up already. */
export function savedMcpDraft({ name, scope, config }: SavedMcpServer): McpDraft {
  return {
    name,
    type: config.url ? "remote" : "local",
    scope: scope === "local" ? "local" : "global",
    enabled: config.enabled !== false,
    command: config.command ?? "",
    args: argumentRows(config.args ?? []),
    environment: savedRows(config.env),
    url: config.url ?? "",
    headers: savedRows(config.headers),
    oauth: config.oauth == null ? "auto" : config.oauth ? "enabled" : "disabled",
    oauthClientId: config.oauthClientId ?? "",
    oauthScopes: (config.oauthScopes ?? []).join(" "),
    cwd: config.cwd ?? "",
    startLimit: seconds(config.startupTimeoutMs),
    callLimit: seconds(config.executionTimeoutMs),
  };
}

function pairs(rows: McpPair[], kind: "environment" | "headers") {
  const seen = new Set<string>();
  const entries: [string, string][] = [];
  for (const [index, row] of rows.entries()) {
    const key = row.key.trim();
    if (!key && !row.value) continue;
    const label = kind === "environment" ? "Environment variable" : "Header";
    if (!key) throw Error(`${label} ${index + 1} needs a name.`);
    if (row.saved !== undefined && row.saved !== key && !row.value)
      throw Error(`${label} ${index + 1} has a new name, so enter its value again.`);
    // A saved name is one the server already runs with.
    const valid =
      row.saved === key ||
      (kind === "environment"
        ? /^[A-Za-z_][A-Za-z0-9_]*$/.test(key)
        : /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(key));
    if (!valid) throw Error(`${label} ${index + 1} has an invalid name.`);
    const identity = kind === "headers" ? key.toLowerCase() : key;
    if (seen.has(identity))
      throw Error(
        `${label} ${index + 1} repeats a name. Keep one row per name.`,
      );
    if (kind === "headers" && /[\x00-\x08\x0a-\x1f\x7f]/.test(row.value))
      throw Error(
        `Header ${index + 1} contains an invalid character in its value.`,
      );
    if (row.value.includes("\0"))
      throw Error(`${label} ${index + 1} contains a null character.`);
    seen.add(identity);
    entries.push([key, row.saved === key && !row.value ? HIDDEN : row.value]);
  }
  return Object.fromEntries(entries);
}

function commandOf(draft: McpDraft) {
  const command = draft.command.trim();
  if (!command || command.includes("\0"))
    throw Error("Enter an executable, such as npx, uvx, or a full path.");
  return command;
}

/** Preserve argument boundaries and values; never interpret shell syntax. */
function argumentsOf(draft: McpDraft) {
  const args: string[] = [];
  for (const [index, row] of draft.args.entries()) {
    const kept = row.argv;
    if (kept && row.key === kept[0] && (row.value === (kept[1] ?? "") || (row.saved && !row.value))) {
      args.push(...kept);
      continue;
    }
    if (!row.key && !row.value) continue;
    if (!row.key)
      throw Error(
        `Argument ${index + 1} needs a flag or positional argument.`,
      );
    if (row.key.includes("\0") || row.value.includes("\0"))
      throw Error(`Argument ${index + 1} contains a null character.`);
    if (row.saved && !row.value)
      throw Error(`Argument ${index + 1} has a new name, so enter its value again.`);
    args.push(row.key);
    if (row.value !== "") args.push(row.value);
  }
  return args;
}

function addressOf(draft: McpDraft) {
  const url = draft.url.trim();
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw Error("Enter a valid HTTP or HTTPS server URL.");
  }
  if (!["http:", "https:"].includes(parsed.protocol))
    throw Error("The server URL must use HTTP or HTTPS.");
  if (parsed.username || parsed.password)
    throw Error(
      "Use a request header for credentials instead of putting them in the URL.",
    );
  return url;
}

const scopesOf = (draft: McpDraft) => [
  ...new Set(draft.oauthScopes.split(/\s+/).filter(Boolean)),
];

/** A limit typed in seconds, in milliseconds; none when left empty. */
function limitOf(text: string, label: string) {
  if (!text.trim()) return null;
  const ms = Math.round(Number(text) * 1000);
  if (!Number.isFinite(ms) || ms <= 0)
    throw Error(`${label} must be a number of seconds above 0.`);
  return ms;
}

const startLimitOf = (draft: McpDraft) => limitOf(draft.startLimit, "The start limit");
const callLimitOf = (draft: McpDraft) => limitOf(draft.callLimit, "The tool call limit");

export function mcpInput(draft: McpDraft): Record<string, unknown> {
  const name = draft.name.trim();
  if (!name || /[\x00-\x1f\x7f]/.test(name))
    throw Error("Enter a server name without control characters.");
  const startupTimeoutMs = startLimitOf(draft);
  const executionTimeoutMs = callLimitOf(draft);
  const common = {
    action: "add",
    name,
    type: draft.type,
    scope: draft.scope,
    enabled: draft.enabled,
    ...(startupTimeoutMs ? { startupTimeoutMs } : {}),
    ...(executionTimeoutMs ? { executionTimeoutMs } : {}),
  };
  if (draft.type === "local")
    return {
      ...common,
      command: commandOf(draft),
      args: argumentsOf(draft),
      environment: pairs(draft.environment, "environment"),
      ...(draft.cwd.trim() ? { cwd: draft.cwd.trim() } : {}),
    };
  return {
    ...common,
    url: addressOf(draft),
    headers: pairs(draft.headers, "headers"),
    ...(draft.oauth !== "auto" ? { oauth: draft.oauth === "enabled" } : {}),
    ...(draft.oauth !== "disabled"
      ? {
          ...(draft.oauthClientId.trim()
            ? { oauthClientId: draft.oauthClientId.trim() }
            : {}),
          oauthScopes: scopesOf(draft),
        }
      : {}),
  };
}

/**
 * The change `draft` makes to `saved`: only the settings that are different
 * now, so whatever the form does not show, or was left alone, stays in the
 * file as it was written. `undefined` when nothing is different.
 */
export function mcpEdit(draft: McpDraft, saved: SavedMcpServer): Record<string, unknown> | undefined {
  const before = savedMcpDraft(saved);
  const settings: [string, (draft: McpDraft) => unknown][] = [
    ["enabled", (draft) => draft.enabled],
    ["startupTimeoutMs", startLimitOf],
    ["executionTimeoutMs", callLimitOf],
    ...(before.type === "local"
      ? ([
          ["command", commandOf],
          ["args", argumentsOf],
          ["environment", (draft) => pairs(draft.environment, "environment")],
          ["cwd", (draft) => draft.cwd.trim()],
        ] as [string, (draft: McpDraft) => unknown][])
      : ([
          // An address left alone may hold a hidden part or a ${VAR}.
          ["url", (draft) => (draft.url.trim() === before.url ? before.url : addressOf(draft))],
          ["headers", (draft) => pairs(draft.headers, "headers")],
          ["oauth", (draft) => (draft.oauth === "auto" ? null : draft.oauth === "enabled")],
          ["oauthClientId", (draft) => draft.oauthClientId.trim()],
          ["oauthScopes", scopesOf],
        ] as [string, (draft: McpDraft) => unknown][])),
  ];
  const changed = settings
    .map(([key, read]) => [key, read(draft), read(before)] as const)
    .filter(([, now, was]) => JSON.stringify(now) !== JSON.stringify(was))
    .map(([key, now]) => [key, now] as const);
  if (!changed.length) return undefined;
  return {
    action: "edit",
    name: saved.name,
    // The system folder's server is changed in the person's own copy of it.
    ...(saved.scope === "system" ? {} : { scope: saved.scope }),
    ...Object.fromEntries(changed),
  };
}

/** Names that usually hold a credential: a token, key, password, cookie… */
const SECRET_NAME = /token|secret|passw|key|auth|bearer|credential|cookie|session|private|signature/i;

/**
 * Whether a row's value looks like something to keep out of a settings
 * file: a credential-named variable or header with a value, or a long
 * unbroken run of letters and digits. A reference (`${…}`) already is.
 */
export function secretLooking(row: McpPair) {
  const value = row.value.trim();
  if (!value || value.includes("${")) return false;
  if (SECRET_NAME.test(row.key)) return true;
  return /^(?=.*\d)(?=.*[A-Za-z])[A-Za-z0-9_\-.~+/=]{24,}$/.test(value);
}

/** The keychain entry a server's row is kept as: `<server>-<name>`, in the
 * characters an entry name may use, starting with a letter or digit. */
export function keychainEntry(server: string, key: string) {
  const name = `${server.trim()}-${key.trim()}`
    .replace(/[^A-Za-z0-9._-]+/g, "-")
    .replace(/^[^A-Za-z0-9]+/, "")
    .slice(0, 120);
  return name || "mcp-secret";
}

/**
 * The secrets a draft keeps in the keychain and the input that names them
 * instead: each row marked to keep and still holding a plain value becomes
 * `${keychain:<entry>}`, and a header's `Bearer`, `Basic` or `Token` scheme
 * stays written before it, so the file still reads as what it is.
 */
export function keychainInput(draft: McpDraft, input = mcpInput(draft)) {
  const secrets: { name: string; secret: string }[] = [];
  const kind = draft.type === "local" ? "environment" : "headers";
  const rows = draft.type === "local" ? draft.environment : draft.headers;
  const values = (input[kind] ?? {}) as Record<string, string>;
  for (const row of rows) {
    const key = row.key.trim();
    if (!row.vault || !secretLooking(row) || !(key in values)) continue;
    const name = keychainEntry(String(input.name), key);
    const scheme = kind === "headers" ? /^(Bearer|Basic|Token)\s+(\S.*)$/i.exec(row.value) : null;
    const secret = scheme ? scheme[2] : row.value;
    secrets.push({ name, secret });
    values[key] = scheme ? `${scheme[1]} \${keychain:${name}}` : `\${keychain:${name}}`;
  }
  return { input, secrets };
}

/** Points the reference to keychain entry `from` in `input`'s environment or
 * headers at entry `to`, which the keychain gave when `from` was taken. */
export function renameKeychainReference(input: Record<string, unknown>, from: string, to: string) {
  for (const kind of ["environment", "headers"]) {
    const values = input[kind] as Record<string, string> | undefined;
    if (!values) continue;
    for (const [key, value] of Object.entries(values))
      values[key] = value.split(`\${keychain:${from}}`).join(`\${keychain:${to}}`);
  }
}
