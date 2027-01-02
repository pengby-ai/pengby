# Pengby in VS Code, Cursor and Windsurf

The Pengby extension puts a project's chats beside its code. It is a client of the same server the terminal UI and Desktop use, so a chat begun in one can go on in another. This page covers installing it, what it does, how it finds the server, and how to build and test it. The code is in [`sdks/vscode`](../sdks/vscode/README.md).

An editor that speaks the Agent Client Protocol (Zed, for one) needs no extension: see [ACP](ACP.md).

## Install

```sh
pengby ide install                    # every editor found here
pengby ide install --editor cursor    # vscode, cursor, windsurf or all
pengby ide status                     # which editors are here, and which version each has
pengby ide uninstall
```

`install` also updates: run it again after updating Pengby. It asks the editor for its list afterwards and reports success only when the new version is on it. If one editor fails, the others still get the extension, and the command exits with an error. `status --json` prints the same facts for scripts.

An editor is found through its command line: `code`, `cursor` or `windsurf` on `PATH`, else the one inside the app in `/Applications` or `~/Applications` (macOS) or in the programs folders (Windows). A `code` that belongs to Cursor or Windsurf does not count as VS Code.

The extension is not in a marketplace. `pengby ide install` takes the first of these:

1. the file given with `--vsix`;
2. the copy inside the `pengby` program, in builds made with `PENGBY_EMBED_VSCODE_EXTENSION` (see [Packaging](#packaging));
3. `pengby-vscode.vsix` in the folder `pengby` is in;
4. for a `pengby` built in a checkout, that checkout's `sdks/vscode`, packaged first (with Node.js) if its sources are newer than its package.

## Use

| Command | Keys | What it does |
| --- | --- | --- |
| Pengby: Open Chat | | Opens the chat where `pengby.openMode` says |
| Pengby: Send Selection to Chat | `⌘⌥L`, `Ctrl+Alt+L` | Attaches the selected lines, or the caret's line, to the next message as `file.ts#L10-L42` and the code |
| Pengby: Ask About Diagnostics | | Sends the open file's errors and warnings, and asks for the cause and the fix |
| Pengby: Show Changes of the Last Turn | | Opens a comparison for each file the last turn changed |
| Pengby: New Chat, Switch Chat | | Starts a chat, or picks one of the project's |
| Pengby: Open in Terminal | | Runs the terminal UI in a terminal beside the editor |
| Pengby: Open in Pengby Desktop | | Opens this folder, and the open chat, in Desktop |
| Pengby: Reconnect | | Looks for the server again, and starts it when there is none |

They are also in the editor's right-click menu or at the top of the chat. The chat streams answers and steps, shows the diff of each edit, and has buttons for approvals. **Always in this session** remembers an approval as it does elsewhere ([what an approval remembers](PERMISSIONS-AND-EXECUTION.md#choose-what-an-approval-remembers)). A message sent while a turn runs steers it. Until the agent has read it, **Edit** and **Remove** under it change it or take it back, on a server with `steer-edit.v1` and in a chat Pengby's own agent answers (see [unread steering](INPUT-QUEUE.md#unread-steering)). A change that comes too late says so and keeps what you typed.

Beside the chat's title are its model and, in a chat on another [engine](ENGINES.md), the engine. Work handed to an engine or a subagent shows its description, and its engine, model and effort where the server tells them; one left in the background stays marked as running after the turn, until its result is in.

| Setting | Default | Meaning |
| --- | --- | --- |
| `pengby.openMode` | `panel` | `panel`, `terminal` or `desktop`. In `terminal`, a selection or a file's problems are pasted into the terminal UI's message box |
| `pengby.path` | | The `pengby` program, if it is neither on `PATH` nor in a usual folder. Read from user settings only, so a project cannot choose the program |
| `pengby.autoStart` | off | Start the server when the window opens, not when the chat is first used |
| `pengby.shareEditorContext` | on | Add one line to each message with the open file and the selected lines. It names them and holds no code; the chip above the message box shows it, and a click leaves it out. Lines you attached are not named twice |

The status bar item says whether this folder's server is connected, starting or not connected. In a window with several folders, the chat follows the folder of the active file.

## How it connects

1. The extension reads the records servers leave in Pengby's cache folder (`workspaces/<id>/runtime.json`), under the same `PENGBY_DATA_DIR`, `PENGBY_HOME` and `XDG_CACHE_HOME` rules as the CLI. A record counts only if it names this folder, its address is on this computer, and the server there answers to the record's token.
2. With no server running, it runs `pengby --workspace <folder> desktop`, the bridge Desktop uses, which starts the folder's server or reuses one and prints its address and token. That server keeps running when the editor closes, as one started by `pengby serve --daemon` does.
3. It follows the server's event stream (`GET /v1/events`), takes what belongs to the open chat, and reconnects after the last event it saw.

The token stays in the extension's own process. The chat view is a web page with no network access and no scripts but its own: it gets text to show and sends back what the person did. Markdown from the chat becomes elements, never HTML, and only web links open. The extension is off in untrusted and virtual workspaces.

## Work on it

```sh
npm --prefix sdks/vscode ci
npm --prefix sdks/vscode run typecheck
npm --prefix sdks/vscode test          # bundles, then runs the unit tests against a mock server
npm --prefix sdks/vscode run package   # sdks/vscode/pengby-vscode.vsix
cargo test -p haarness-cli ide::       # the CLI, against stand-in editors
python3 scripts/test-vscode.py --editor code   # against a real server, then inside a real VS Code
```

The last one uses the echo provider, so it calls no model, and gives the editor and Pengby folders of their own. A VS Code window opens for a few seconds. Without `--editor` it checks the extension's modules only.

To try a build by hand without touching your own editor:

```sh
code --user-data-dir /tmp/ide/user --extensions-dir /tmp/ide/extensions --install-extension sdks/vscode/pengby-vscode.vsix
code --user-data-dir /tmp/ide/user --extensions-dir /tmp/ide/extensions .
```

The extension uses the TypeScript SDK's client from source, so a changed route reaches it when the SDK is generated again.

### Packaging

`npm run package` writes the `.vsix` itself, with fixed dates, so the same sources give the same file. To put it inside a `pengby` build:

```sh
PENGBY_EMBED_VSCODE_EXTENSION="$PWD/sdks/vscode/pengby-vscode.vsix" cargo build --release -p haarness-cli
```

The path must be absolute, and a file that is no `.vsix` fails the build. The extension carries the version of the Cargo workspace: change both together (a unit test compares them).
