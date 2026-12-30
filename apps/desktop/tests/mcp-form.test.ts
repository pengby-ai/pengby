import { test } from "node:test";
import assert from "node:assert/strict";
import {
  keychainEntry,
  keychainInput,
  mcpEdit,
  mcpInput,
  newMcpDraft,
  renameKeychainReference,
  savedMcpDraft,
  secretLooking,
  type SavedMcpServer,
} from "../src/renderer/mcp-form";

test("local MCP form preserves ordered argv and environment values without shell parsing", () => {
  const draft = newMcpDraft();
  Object.assign(draft, {
    name: " tools ",
    command: " /path with spaces/server ",
    scope: "local",
  });
  draft.args = [
    { key: "-y", value: "" },
    { key: "package-name", value: "" },
    { key: "--directory", value: "/project with spaces" },
    { key: "--filter=x=y", value: "" },
    { key: "$(literal)", value: "  preserve  " },
    { key: "", value: "" },
  ];
  draft.environment = [
    { key: " API_KEY ", value: " secret=with spaces " },
    { key: "EMPTY", value: "" },
  ];
  draft.url = "https://inactive.test";
  draft.headers = [{ key: "invalid header", value: "ignored" }];
  assert.deepEqual(mcpInput(draft), {
    action: "add",
    name: "tools",
    type: "local",
    scope: "local",
    enabled: true,
    command: "/path with spaces/server",
    args: [
      "-y",
      "package-name",
      "--directory",
      "/project with spaces",
      "--filter=x=y",
      "$(literal)",
      "  preserve  ",
    ],
    environment: { API_KEY: " secret=with spaces ", EMPTY: "" },
  });
});

test("remote MCP form isolates headers and OAuth from the local draft", () => {
  const draft = newMcpDraft();
  Object.assign(draft, {
    name: "remote",
    type: "remote",
    url: " https://mcp.example.test/tools ",
    enabled: false,
    oauthClientId: " client-id ",
    oauthScopes: "read write read",
  });
  draft.headers = [{ key: "Authorization", value: "Bearer fixture" }];
  draft.environment = [{ key: "", value: "inactive" }];
  assert.deepEqual(mcpInput(draft), {
    action: "add",
    name: "remote",
    type: "remote",
    scope: "global",
    enabled: false,
    url: "https://mcp.example.test/tools",
    headers: { Authorization: "Bearer fixture" },
    oauthClientId: "client-id",
    oauthScopes: ["read", "write"],
  });
  draft.oauth = "disabled";
  const disabled = mcpInput(draft);
  assert.equal(disabled.oauth, false);
  assert.ok(!("oauthClientId" in disabled));
  assert.ok(!("oauthScopes" in disabled));
  draft.oauth = "enabled";
  assert.equal(mcpInput(draft).oauth, true);
});

test("MCP validation rejects duplicate names, malformed targets and incomplete rows without exposing values", () => {
  const draft = newMcpDraft();
  Object.assign(draft, { name: "local", command: "npx" });
  draft.args = [{ key: "", value: "sensitive" }];
  assert.throws(() => mcpInput(draft), /Argument 1 needs/);
  draft.args = [];
  draft.environment = [
    { key: "KEY", value: "secret" },
    { key: "KEY", value: "other" },
  ];
  assert.throws(() => mcpInput(draft), /Environment variable 2 repeats a name/);
  draft.environment = [{ key: "bad name", value: "secret" }];
  assert.throws(() => mcpInput(draft), /invalid name/);
  Object.assign(draft, { type: "remote", url: "file:///tmp/mcp" });
  assert.throws(() => mcpInput(draft), /must use HTTP/);
  draft.url = "https://user:secret@example.test";
  assert.throws(() => mcpInput(draft), /request header/);
  draft.url = "https://example.test";
  draft.headers = [
    { key: "Authorization", value: "secret" },
    { key: "authorization", value: "secret" },
  ];
  assert.throws(() => mcpInput(draft), /Header 2 repeats a name/);
  draft.headers = [
    { key: "Authorization", value: "secret\r\nInjected: value" },
  ];
  assert.throws(
    () => mcpInput(draft),
    /Header 1 contains an invalid character/,
  );
  draft.headers = [{ key: "", value: "secret" }];
  assert.throws(() => mcpInput(draft), /Header 1 needs a name/);
});

test("a secret-looking value offers the keychain, and a kept one is written as a reference", () => {
  const draft = newMcpDraft();
  Object.assign(draft, { name: "git hub", type: "remote", url: "https://mcp.example.test/mcp" });
  draft.headers = [
    { key: "Authorization", value: "Bearer ghp_0123456789abcdefghij", vault: true },
    { key: "X-Api-Key", value: "k-1", vault: true },
    { key: "X-Trace", value: "on", vault: true },
    { key: "X-Token", value: "${TEAM_TOKEN}", vault: true },
    { key: "X-Plain-Token", value: "kept-as-written" },
  ];
  // Named like a credential, or a long run of letters and digits; never a reference or a blank.
  assert.equal(secretLooking(draft.headers[0]), true);
  assert.equal(secretLooking({ key: "NOTE", value: "a1b2c3d4e5f6g7h8i9j0k1l2m3" }), true);
  assert.equal(secretLooking(draft.headers[2]), false);
  assert.equal(secretLooking(draft.headers[3]), false);
  assert.equal(secretLooking({ key: "API_KEY", value: "  " }), false);
  const { input, secrets } = keychainInput(draft);
  // The scheme stays written, so the file still says what the header is.
  assert.deepEqual(input.headers, {
    Authorization: "Bearer ${keychain:git-hub-Authorization}",
    "X-Api-Key": "${keychain:git-hub-X-Api-Key}",
    "X-Trace": "on",
    "X-Token": "${TEAM_TOKEN}",
    "X-Plain-Token": "kept-as-written",
  });
  assert.deepEqual(secrets, [
    { name: "git-hub-Authorization", secret: "ghp_0123456789abcdefghij" },
    { name: "git-hub-X-Api-Key", secret: "k-1" },
  ]);
  assert.equal(keychainEntry("a/b", "TOKEN"), "a-b-TOKEN");
  // An entry name starts with a letter or digit, whatever the server is called.
  assert.equal(keychainEntry("_hidden", "TOKEN"), "hidden-TOKEN");
  assert.equal(keychainEntry("日本", "TOKEN"), "TOKEN");
  assert.equal(keychainEntry("日本", "_"), "mcp-secret");
  // When the keychain gives another name (the first was taken), the reference follows it.
  renameKeychainReference(input, "git-hub-Authorization", "git-hub-Authorization-2");
  assert.equal((input.headers as Record<string, string>).Authorization, "Bearer ${keychain:git-hub-Authorization-2}");
  assert.equal((input.headers as Record<string, string>)["X-Api-Key"], "${keychain:git-hub-X-Api-Key}");
  // A local server keeps its environment the same way.
  const local = newMcpDraft();
  Object.assign(local, { name: "files", command: "server" });
  local.environment = [{ key: "GITHUB_TOKEN", value: "ghp_x", vault: true }];
  assert.deepEqual(keychainInput(local).input.environment, { GITHUB_TOKEN: "${keychain:files-GITHUB_TOKEN}" });
});

/** A local server with a setting of every kind, as Pengby reports one. */
const files: SavedMcpServer = {
  name: "files",
  scope: "local",
  config: {
    command: "npx",
    args: ["-y", "@fixture/files", "--root", ".", "--api-key", "<redacted>", "", "--token=<redacted>"],
    env: { TOKEN: "<redacted>", "odd.name": "<redacted>" },
    cwd: "tools",
    timeoutMs: 90_000,
    startupTimeoutMs: 1_500,
    enabled: true,
  },
};

test("an edited server fills the form with its settings, its secrets left out", () => {
  const draft = savedMcpDraft(files);
  assert.equal(draft.command, "npx");
  assert.deepEqual(
    draft.args.map((row) => [row.key, row.value]),
    [["-y", ""], ["@fixture/files", ""], ["--root", "."], ["--api-key", ""], ["", ""], ["--token=<redacted>", ""]],
  );
  assert.deepEqual(draft.environment.map((row) => [row.key, row.value]), [["TOKEN", ""], ["odd.name", ""]]);
  assert.equal(draft.cwd, "tools");
  assert.equal(draft.startLimit, "1.5");
  assert.equal(draft.callLimit, "");
});

test("an edit saves only what is different", () => {
  assert.equal(mcpEdit(savedMcpDraft(files), files), undefined);
  const draft = savedMcpDraft(files);
  draft.callLimit = "600";
  draft.enabled = false;
  assert.deepEqual(mcpEdit(draft, files), {
    action: "edit",
    name: "files",
    scope: "local",
    enabled: false,
    executionTimeoutMs: 600_000,
  });
  // Emptied, a setting goes back to Pengby's own.
  const cleared = savedMcpDraft(files);
  cleared.cwd = " ";
  cleared.startLimit = "";
  assert.deepEqual(mcpEdit(cleared, files), {
    action: "edit",
    name: "files",
    scope: "local",
    cwd: "",
    startupTimeoutMs: null,
  });
});

test("a hidden value stays as saved until another is typed", () => {
  const draft = savedMcpDraft(files);
  draft.environment[0].value = "new";
  draft.environment.push({ key: "LOG", value: "debug" });
  draft.args[2].value = "/srv";
  const change = mcpEdit(draft, files)!;
  assert.deepEqual(change.environment, { TOKEN: "new", "odd.name": "<redacted>", LOG: "debug" });
  assert.deepEqual(change.args, ["-y", "@fixture/files", "--root", "/srv", "--api-key", "<redacted>", "", "--token=<redacted>"]);
  // Under another name nothing says what the value was.
  const renamed = savedMcpDraft(files);
  renamed.environment[0].key = "API_TOKEN";
  assert.throws(() => mcpEdit(renamed, files), /Environment variable 1 has a new name/);
  const flag = savedMcpDraft(files);
  flag.args[3].key = "--key";
  assert.throws(() => mcpEdit(flag, files), /Argument 4 has a new name/);
});

test("an edited remote server keeps an address it cannot show whole, and its OAuth settings", () => {
  const remote: SavedMcpServer = {
    name: "docs",
    scope: "global",
    config: {
      url: "https://${DOCS_HOST}/mcp?key=<redacted>",
      headers: { Authorization: "<redacted>" },
      headersHelper: "<redacted>",
      oauthClientId: "team",
      oauthScopes: ["read", "write"],
    },
  };
  assert.equal(mcpEdit(savedMcpDraft(remote), remote), undefined);
  const draft = savedMcpDraft(remote);
  draft.oauth = "disabled";
  assert.deepEqual(mcpEdit(draft, remote), { action: "edit", name: "docs", scope: "global", oauth: false });
  draft.oauth = "auto";
  draft.oauthClientId = "";
  draft.oauthScopes = "read";
  assert.deepEqual(mcpEdit(draft, remote), {
    action: "edit",
    name: "docs",
    scope: "global",
    oauthClientId: "",
    oauthScopes: ["read"],
  });
  draft.url = "ftp://example.test";
  assert.throws(() => mcpEdit(draft, remote), /must use HTTP/);
  // The system folder's server is changed in a version of the person's own.
  const shared = { ...remote, scope: "system" as const };
  const own = savedMcpDraft(shared);
  own.enabled = false;
  assert.deepEqual(mcpEdit(own, shared), { action: "edit", name: "docs", enabled: false });
});

test("an edited secret can move to the keychain, and an unchanged one is left where it is", () => {
  const draft = savedMcpDraft(files);
  draft.environment[0] = { ...draft.environment[0], value: "ghp_fixture", vault: true };
  const { input, secrets } = keychainInput(draft, mcpEdit(draft, files));
  assert.deepEqual(input.environment, { TOKEN: "${keychain:files-TOKEN}", "odd.name": "<redacted>" });
  assert.deepEqual(secrets, [{ name: "files-TOKEN", secret: "ghp_fixture" }]);
  const other = savedMcpDraft(files);
  other.cwd = "elsewhere";
  assert.deepEqual(keychainInput(other, mcpEdit(other, files)).secrets, []);
});

test("time limits are typed in seconds and saved in milliseconds", () => {
  const draft = newMcpDraft();
  Object.assign(draft, { name: "slow", command: "server", startLimit: "300", callLimit: "0.5", cwd: " tools " });
  const input = mcpInput(draft);
  assert.equal(input.startupTimeoutMs, 300_000);
  assert.equal(input.executionTimeoutMs, 500);
  assert.equal(input.cwd, "tools");
  for (const wrong of ["0", "-1", "soon"]) {
    draft.callLimit = wrong;
    assert.throws(() => mcpInput(draft), /number of seconds above 0/);
  }
});
