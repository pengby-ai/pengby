import { spawn } from "node:child_process";
import { access } from "node:fs/promises";
import { constants } from "node:fs";
import { delimiter, dirname, join } from "node:path";
import { homedir } from "node:os";
import type { ExternalApp } from "../shared";

/**
 * The editors and terminals a project, a worktree or a file can be opened
 * in. Only what is installed is offered: an app bundle on macOS, a program
 * on the PATH or in its usual folder elsewhere. Each is started with the
 * path as one argument of its own; nothing goes through a shell.
 */
interface Known {
  id: string;
  name: string;
  kind: ExternalApp["kind"];
  /** macOS bundle names, without `.app`. */
  mac?: string[];
  /** Program names on Linux and Windows. */
  bin?: string[];
  /** Where Windows installers put it, under a folder the environment names. */
  windows?: [variable: string, path: string][];
  /** How a terminal is told its folder; without it, it is the last argument. */
  folder?: (path: string) => string[];
}
const KNOWN: Known[] = [
  { id: "cursor", name: "Cursor", kind: "editor", mac: ["Cursor"], bin: ["cursor"], windows: [["LOCALAPPDATA", "Programs/cursor/Cursor.exe"]] },
  { id: "vscode", name: "VS Code", kind: "editor", mac: ["Visual Studio Code"], bin: ["code"], windows: [["LOCALAPPDATA", "Programs/Microsoft VS Code/Code.exe"], ["ProgramFiles", "Microsoft VS Code/Code.exe"]] },
  { id: "zed", name: "Zed", kind: "editor", mac: ["Zed"], bin: ["zed", "zeditor"], windows: [["LOCALAPPDATA", "Programs/Zed/Zed.exe"]] },
  { id: "windsurf", name: "Windsurf", kind: "editor", mac: ["Windsurf"], bin: ["windsurf"], windows: [["LOCALAPPDATA", "Programs/Windsurf/Windsurf.exe"]] },
  { id: "xcode", name: "Xcode", kind: "editor", mac: ["Xcode"] },
  { id: "intellij", name: "IntelliJ IDEA", kind: "editor", mac: ["IntelliJ IDEA", "IntelliJ IDEA CE"], bin: ["idea"] },
  { id: "sublime", name: "Sublime Text", kind: "editor", mac: ["Sublime Text"], bin: ["subl"], windows: [["ProgramFiles", "Sublime Text/sublime_text.exe"]] },
  { id: "ghostty", name: "Ghostty", kind: "terminal", mac: ["Ghostty"], bin: ["ghostty"], folder: (path) => ["--working-directory=" + path] },
  { id: "iterm", name: "iTerm", kind: "terminal", mac: ["iTerm"] },
  { id: "warp", name: "Warp", kind: "terminal", mac: ["Warp"] },
  { id: "terminal", name: "Terminal", kind: "terminal", mac: ["Utilities/Terminal"] },
  { id: "windows-terminal", name: "Windows Terminal", kind: "terminal", windows: [["LOCALAPPDATA", "Microsoft/WindowsApps/wt.exe"]], folder: (path) => ["-d", path] },
  { id: "gnome-terminal", name: "GNOME Terminal", kind: "terminal", bin: ["gnome-terminal"], folder: (path) => ["--working-directory=" + path] },
  { id: "konsole", name: "Konsole", kind: "terminal", bin: ["konsole"], folder: (path) => ["--workdir", path] },
  { id: "kitty", name: "kitty", kind: "terminal", bin: ["kitty"], folder: (path) => ["--directory", path] },
];

/** An installed app and how it starts. */
interface Found extends ExternalApp {
  target: string;
  folder?: Known["folder"];
}
export interface Finder {
  platform: string;
  env: NodeJS.ProcessEnv;
  home: string;
  /** Whether a file or bundle is there (`run`: and can be started). */
  exists: (path: string, run: boolean) => Promise<boolean>;
}
const real: Finder = {
  platform: process.platform,
  env: process.env,
  home: homedir(),
  exists: (path, run) =>
    access(path, run ? constants.X_OK : constants.F_OK).then(
      () => true,
      () => false,
    ),
};

async function first(paths: string[], exists: (path: string) => Promise<boolean>) {
  const there = await Promise.all(paths.map(exists));
  return paths.find((_, index) => there[index]);
}

export async function findApps(finder: Finder = real): Promise<Found[]> {
  const { platform, env, home } = finder;
  const path = (env.PATH ?? env.Path ?? "").split(platform === "win32" ? ";" : delimiter).filter(Boolean);
  const found = await Promise.all(
    KNOWN.map(async (app): Promise<Found | undefined> => {
      const base = { id: app.id, name: app.name, kind: app.kind, folder: app.folder };
      if (platform === "darwin") {
        const places = (app.mac ?? []).flatMap((name) =>
          ["/Applications", "/System/Applications", join(home, "Applications")].map((root) => join(root, name + ".app")),
        );
        const target = await first(places, (item) => finder.exists(item, false));
        return target ? { ...base, target } : undefined;
      }
      const places =
        platform === "win32"
          ? (app.windows ?? []).flatMap(([variable, rest]) => (env[variable] ? [join(env[variable]!, rest)] : []))
          : (app.bin ?? []).flatMap((name) => path.map((folder) => join(folder, name)));
      const target = await first(places, (item) => finder.exists(item, platform !== "win32"));
      return target ? { ...base, target } : undefined;
    }),
  );
  return found.filter((item): item is Found => !!item);
}

/** The program and arguments that open `path` in `app`; `file` says that it
 * is a file, which a terminal opens the folder of. */
export function openCommand(app: Found, path: string, file: boolean, platform: string): [string, string[]] {
  const at = file && app.kind === "terminal" ? dirname(path) : path;
  // Launch Services starts the app or hands it the path when it runs already.
  if (platform === "darwin") return ["/usr/bin/open", ["-a", app.target, at]];
  return [app.target, app.kind === "terminal" && app.folder ? app.folder(at) : [at]];
}

/** How long a list of installed apps is taken to hold. */
const FRESH_MS = 60_000;

export function createExternalApps(options: { finder?: Finder; run?: typeof spawn; now?: () => number } = {}) {
  const finder = options.finder ?? real;
  const run = options.run ?? spawn;
  const now = options.now ?? Date.now;
  let read: { at: number; apps: Promise<Found[]> } | undefined;
  const apps = () => {
    if (!read || now() - read.at > FRESH_MS) read = { at: now(), apps: findApps(finder) };
    return read.apps;
  };
  return {
    list: async (): Promise<ExternalApp[]> => (await apps()).map(({ id, name, kind }) => ({ id, name, kind })),
    async open(id: string, path: string, file: boolean) {
      const app = (await apps()).find((item) => item.id === id);
      if (!app) throw new Error("That app is not on this computer any more.");
      const [program, args] = openCommand(app, path, file, finder.platform);
      await new Promise<void>((resolve, reject) => {
        const child = run(program, args, { detached: true, stdio: "ignore" });
        child.once("error", () => reject(new Error("The app could not be started.")));
        // An editor may stay in front of its own process for as long as it
        // is open: it has started once it runs.
        child.once("spawn", () => {
          child.unref();
          resolve();
        });
      });
    },
  };
}
