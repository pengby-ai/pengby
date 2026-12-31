import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import test from "node:test";
import { createExternalApps, findApps, openCommand, type Finder } from "../src/main/external-apps";

const finder = (platform: string, there: string[], env: NodeJS.ProcessEnv = {}): Finder => ({
  platform, env, home: "/home/ada", exists: async (path) => there.includes(path.replaceAll("\\", "/")),
});

test("only what is installed is offered, wherever its bundle is", async () => {
  const apps = await findApps(finder("darwin", ["/Applications/Cursor.app", "/home/ada/Applications/Zed.app", "/System/Applications/Utilities/Terminal.app"]));
  assert.deepEqual(apps.map((app) => [app.name, app.kind]), [["Cursor", "editor"], ["Zed", "editor"], ["Terminal", "terminal"]]);
});

test("Linux finds programs on the PATH, Windows in their usual folders", async () => {
  const linux = await findApps(finder("linux", ["/usr/bin/code", "/opt/bin/kitty"], { PATH: "/usr/bin:/opt/bin" }));
  assert.deepEqual(linux.map((app) => app.target), ["/usr/bin/code", "/opt/bin/kitty"]);
  const windows = await findApps(finder("win32", ["C:/Local/Programs/Zed/Zed.exe"], { LOCALAPPDATA: "C:/Local" }));
  assert.deepEqual(windows.map((app) => app.id), ["zed"]);
});

test("a file opens in an editor, and its folder in a terminal", async () => {
  const [code, kitty] = await findApps(finder("linux", ["/b/code", "/b/kitty"], { PATH: "/b" }));
  assert.deepEqual(openCommand(code, "/work/a b/x.ts", true, "linux"), ["/b/code", ["/work/a b/x.ts"]]);
  assert.deepEqual(openCommand(kitty, "/work/a b/x.ts", true, "linux"), ["/b/kitty", ["--directory", "/work/a b"]]);
  const [mac] = await findApps(finder("darwin", ["/Applications/Ghostty.app"]));
  assert.deepEqual(openCommand(mac, "/work/x", false, "darwin"), ["/usr/bin/open", ["-a", "/Applications/Ghostty.app", "/work/x"]]);
});

test("an app starts on its own, without a shell, and one that cannot says so", async () => {
  const runs: unknown[][] = [];
  let outcome = "spawn";
  const run = ((...args: unknown[]) => {
    runs.push(args);
    const child = Object.assign(new EventEmitter(), { unref() {} });
    queueMicrotask(() => child.emit(outcome, new Error("no")));
    return child;
  }) as never;
  const apps = createExternalApps({ finder: finder("linux", ["/b/code"], { PATH: "/b" }), run });
  assert.deepEqual(await apps.list(), [{ id: "vscode", name: "VS Code", kind: "editor" }]);
  await apps.open("vscode", "/work/$(x)", false);
  assert.deepEqual(runs[0], ["/b/code", ["/work/$(x)"], { detached: true, stdio: "ignore" }]);
  outcome = "error";
  await assert.rejects(apps.open("vscode", "/work", false), /could not be started/);
  await assert.rejects(apps.open("gone", "/work", false), /not on this computer/);
});
