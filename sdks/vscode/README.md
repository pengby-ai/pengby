# Pengby for VS Code

Chat with [Pengby](https://pengby.com) beside your code, in VS Code, Cursor and Windsurf. The chat runs on
your computer, in the folder you have open, and is the same chat the terminal UI and Pengby Desktop show.

Needs the `pengby` program. If you have it, `pengby ide install` sets this extension up in every editor it finds.

| Command | What it does |
| --- | --- |
| **Pengby: Open Chat** | Opens the chat in the side bar, or where `pengby.openMode` says |
| **Pengby: Send Selection to Chat** (`⌘⌥L`, `Ctrl+Alt+L`) | Puts the selected lines in the message box, with their file and line numbers |
| **Pengby: Ask About Diagnostics** | Asks what causes the errors and warnings of the open file |
| **Pengby: Show Changes of the Last Turn** | Compares each file the last turn changed |
| **Pengby: Switch Chat**, **New Chat** | Moves between this project's chats |
| **Pengby: Open in Terminal** | Opens the terminal UI beside the editor |
| **Pengby: Open in Pengby Desktop** | Opens this folder, and the open chat, in Desktop |

In the side bar you see answers as they are written and each step with the change it made, and you approve
or reject what needs your say. A message sent while Pengby works steers it; until the agent has read it,
**Edit** and **Remove** under the message change it or take it back. Above the message box is the file and
selection the chat is told about; click it to leave it out.

The top of the chat names the model that answers, or the coding agent and its model in a chat that runs on
one. Work handed to another agent shows who does it, and stays marked as running while it goes on in the
background.

## Settings

- `pengby.openMode`: `panel` (the side bar, as installed), `terminal` or `desktop`.
- `pengby.path`: the `pengby` program, when it is in an unusual place.
- `pengby.autoStart`: start the folder's server when the window opens. Otherwise it starts when you open the chat.
- `pengby.shareEditorContext`: tell the chat which file is open and what is selected.

The extension talks only to the Pengby server on this computer. It works in trusted workspaces only,
because Pengby runs commands and edits files there.
