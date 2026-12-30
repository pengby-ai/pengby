# Other coding agents as engines

Pengby can run a chat on another vendor's coding agent that is installed on this computer, or
hand a piece of work to one and carry on. The agent keeps its own sign-in, models and tools;
Pengby keeps the chat: its history, its queue, its approvals and its undo. No API key of
Pengby's is needed for a chat on an engine.

Pengby knows Claude Code, Codex, Antigravity, OpenCode, GitHub Copilot, Cursor Agent, Gemini CLI,
Kiro, Pi, Muse Code, fx, Hermes Agent and Grok Build. Any other program that speaks the
[Agent Client Protocol](https://agentclientprotocol.com) can be added.

## Turning one on

Pengby looks for engines by itself and starts none of them until you turn it on.

```sh
pengby engines list                   # what is there, and what is on
pengby engines enable codex
pengby engines login codex            # the engine's own sign-in, in this terminal
pengby engines probe codex            # version, sign-in, models, limits
pengby --engine codex                 # a chat on it
pengby run --engine codex "Why does the parser reject tabs?"
pengby engines add claude-work --driver claude-code --config-dir ~/.claude-work
pengby engines add mine --command my-agent --arg acp
pengby engines registry               # engines of the public ACP registry
pengby engines install <id>           # starts off, like any other
```

A program from the registry has to match the SHA-256 published for it; one without a published sum
needs `--allow-unverified`. An entry that npm or Python packages provide is not
checked this way: `verified` is `false` for it, and `npx` or `uvx` fetches it when the engine
starts.

Some engines (Antigravity among them) name their models and modes only inside a session. Pengby
opens one to look, remembers it for that engine and `configDir` in `engine-probe-sessions.json` in
the server's data folder, and goes back to it for every later look, so checking an engine never
fills its own history with empty conversations. A new one is opened only when the engine no longer
has the last or no longer says what it can do on going back to it, or cannot go back to a session
at all.

`engines` in the **global** `pengby.json` holds the same settings:

```jsonc
{
  "engines": {
    "codex": { "enabled": true, "model": "gpt-5" },
    "claude-code": { "enabled": true, "autoDelegate": true },
    "claude-work": { "driver": "claude-code", "configDir": "~/.claude-work", "enabled": true }
  }
}
```

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Pengby may start it at all |
| `direct` | `true` | Chats can run on it |
| `delegate` | `true` | Pengby's agent can hand it work you ask it to have |
| `autoDelegate` | `false` | Pengby's agent may hand it work by its own choice |
| `driver` | the id | The known engine this is another account of |
| `name`, `model`, `mode` | the engine's | The name shown, and the model and mode to start in |
| `protocol`, `command`, `args`, `env` | the engine's | How to start a program Pengby does not know, or another copy of one it does |
| `configDir` | the engine's | The folder that holds this account's sign-in |
| `hostMcp` | `true` | Give the engine Pengby's own tools ([below](#pengbys-tools-in-an-engine)) |

**A project cannot touch any of this.** `engines` in a project's `.pengby/pengby.json` or
`config.toml` is dropped whole, with a warning, whether or not the project is trusted: these keys
choose which program runs on your computer and which account pays for it. Requests to change them
over the API are refused when they come from a program Pengby started, such as an agent's command.

A Pengby Cloud workspace has no engines. Its server does not list `engines.v1`, and the routes
answer that it runs Pengby's own agent only.

## Chats on an engine

`AgentRuntime` admits, stores and streams every turn the same way; only the loop inside differs
(`crates/haarness-core/src/runtime/external.rs`). The runtime knows engines through
`ExternalEnginePort` alone, which `EngineHub` in `haarness-server` implements over
`haarness-harnesses`.

- **Capabilities.** `Thread.capabilities` says what the chat's engine can do. Clients offer what it
  lists rather than checking which engine it is.
- **Steer and Queue.** Queue works on every engine. Steer joins the running turn where the engine
  can take a message in (`steer`); elsewhere the message waits and becomes the next turn.
- **Approvals.** What the engine asks becomes an ordinary Pengby request, with `engineName`, the
  engine's own answers in `options`, and `overrideReason` when it asks although the chat is in Auto
  or Yolo. A reply can name the answer with `optionId`; clients that only send `decision` still work.
  Your deny rules, and your ask rules for particular files or commands, hold for everything the
  engine asks about.
- **What an engine does not ask, Pengby cannot decide.** Its own settings come first: Antigravity
  with its permission preset on Auto, for one, writes files inside and outside the project without
  a word to Pengby. `sandboxDescription` says what holds each engine.
- **Compaction.** `/compact` asks the engine to shorten its own conversation and leaves the chat's
  history as it is. An engine that cannot be asked answers `400`.
- **Undo.** Where the engine can take turns back (`rollbackConversation`), it does so first, and no
  file changes if it refuses. Elsewhere files are put back and the engine's session is dropped, so
  the next message starts a new one that is told of the chat as it now stands. Undo and redo wait
  while another chat works in the same folder.
- **Forks** copy the engine's session when it can and its session holds exactly what the fork does;
  otherwise the fork starts a new session with an account of the chat.
- **Another account.** `PATCH /v1/threads/{id}` changes the model, or the account where both see the
  same sessions (`continuationGroup`). Any other change of engine is a handoff and answers `409`.

After a restart the next message resumes the engine's session. If the engine no longer has it, a
new one starts from the chat's history.

## In the terminal

`crates/haarness-tui/src/engines.rs` holds all the TUI knows of engines, and none of it by name:
what it offers comes from `Thread.capabilities` and `GET /v1/engines`. A server without `engines.v1`
is never asked, and none of this shows.

- `/engines` lists what is installed and what could be. An engine's page turns it on, says what it
  may be used for, asks it for its models and state, and runs its own sign-in in Pengby's terminal,
  over SSH too. **Add engine** takes a name and the command of any program that speaks the protocol.
- `/models` has a shelf for engines below Pengby's own models. Picking one in a new chat starts the
  chat there; in a chat with messages it asks whether to hand the chat off or fork it. `/handoff`
  asks the same without choosing a model.
- `/agent` and `@` show the engine beside an agent that has one, and why it cannot run now.
- `@name` in one of Pengby's own chats offers the engines that take work, except to the plan agent.
  The work shows as a task row with the engine's step, step count and time. Once it is over,
  `/promote`, or Alt+P in the task's view, makes it a chat of its own.
- A chat offers only what its engine can do. `/btw` and `/compact` say so where it cannot, Ctrl+Y
  steps through the approval modes it works in, and with no `steer` Enter queues, marked **Queue**
  on the line under the prompt.
- `engine.limit` shows above the prompt until the next turn, a change of engine or the reset time.

## Handing a chat over

`POST /v1/threads/{id}/handoff` moves a chat to another engine or back to Pengby's own agent, in
place or as a copy (`"mode": "fork"`). A `handoff` item marks the spot. The next engine gets a short
account of the chat: how it began, the files changed, the open tasks and the latest messages. When
it can use Pengby's tools, it reads the rest with `pengby_thread_read`.

## Handing out work

With an engine on, Pengby's agent has the `delegate_harness` tool in chats that may change files.
Ask in your own words ("have codex review this") or with `@codex`.

- Unless the engine has `autoDelegate`, the message that started the turn has to name it. Text in
  code fences and quoted lines, file names such as `CLAUDE.md`, and "without codex" do not count. A
  refused call tells the agent to do the work itself.
- It then asks for the `delegate_harness` permission, once per engine with Always. The request
  shows the engine, what sandbox it runs in, the task and the folder.
- The work runs in a child chat on the engine. Several run side by side. Its own requests appear
  under the parent chat with the task's name.
- `POST /v1/threads/{id}/promote` makes that child a chat of your own, in the same session.

An engine cannot hand work on, and neither can a subagent or the plan agent.

## Agents that run on an engine

An agent of your own can name the engine it runs on, and one of that engine's models:

```markdown
---
description: Reads a change twice before it goes out
engine: codex
model: gpt-5.5
skills: release-checklist
---
Review the change as its next maintainer would.
```

`engine` takes an id from `pengby engines list`, or one of an engine's short names (`claude`,
`agy`). An engine you added goes by its exact id. `native` and `pengby` say that the agent stays on
Pengby. An agent without the field does too, and so do Pengby's built-in agents whatever a file
says. The same key works in a JSON `agent` entry, `pengby agent create --runs-on codex` writes it,
and Desktop has it beside the model in Settings → Agents.

- **A chat with the agent** starts on its engine, in Desktop's and the terminal's agent pickers and
  with `pengby --agent NAME` or `pengby run --agent NAME`. The engine is told the agent's prompt and
  the text of the skills it lists, again after a restart. In a chat on another engine, choosing the
  agent asks for a [handoff](#handing-a-chat-over) first.
- **Work for the agent** (`@name`, the `task` tool, a command with `agent:` and `context: fork`)
  runs in a child chat on the engine, as [work handed out](#handing-out-work) does, with the same
  approval, task row and **Continue in** button.
- **The engine is never opened by a file.** An agent cannot turn an engine on, or change its
  program, arguments or account. When its engine is off, missing or not allowed to take the chat or
  the work, Pengby says which and runs nothing in its place. `pengby doctor` names every agent whose
  engine is off, missing or unknown before you run into it.
- **Work needs your word.** Unless the engine has `autoDelegate`, the message that started the turn
  has to name the agent or its engine. For an agent that comes with a project, whose name may be any
  word, only `@name` and "the NAME agent" count. What a message quotes or attaches does not. A
  project's `default_agent` on an engine without `autoDelegate` waits until you choose it yourself.
- **What only Pengby can hold an agent to is left out.** Another engine has its own tools and
  approvals, so `tools`, `permission`, `mcpServers`, `hooks`, `steps` and the sampling fields do
  nothing there, and `pengby doctor` and the daemon log list those an agent sets. Its denials and
  asks still count for what the engine asks Pengby about; what it allows never answers for you.
- **An agent that may not change files** (`permissionMode: plan`, or editing and writing switched off
  or denied) runs in the engine's planning mode. An engine without one does not run it.

`GET /v1/agents` gives the engine as `engine`, and a handoff takes the agent as `targetAgent`. The
rules are in `crates/haarness-core/src/runtime/engine_agents.rs`, and what counts as naming an agent
in `crates/haarness-core/src/wish.rs`.

## Pengby's tools in an engine

Engines that take MCP servers over HTTP get one called `pengby`, at `POST /v1/threads/{id}/mcp`:

| Tools | What they reach |
| --- | --- |
| `pengby_thread_read` | This chat's history, page by page |
| `pengby_memory_read`, `pengby_memory_write` | What Pengby remembers of the project |
| `preview`, `preview_*` | Canvas and file previews |
| `browser_*` | Desktop's browser or your Chrome |
| `mac_*` | This Mac's apps, when computer use is on |

A call runs under the chat's rules and raises Pengby's own card, so nothing is asked twice, and
only while a turn runs. The address is safe to hand to a program:

- Each session has its own random token, for its one chat. It opens no other route, and the
  server's own token does not open this one.
- The token stops working the moment the session closes, the engine exits or its settings change,
  so a copy the engine wrote to disk is worthless afterwards. The server keeps only its hash.
- Only a direct connection from this computer is answered.

A server without a loopback address offers no tools, and the engine works without them.

Pengby also marks every engine process it starts. Whatever that process or its children send the
server counts as an agent's, even with the server's own token: it cannot answer approvals, change
the approval mode, create schedules, change engines or hand chats over.

## Tests

- `crates/haarness-server/tests/engines.rs`: chats, approvals, undo, forks, handoff and delegation
  against a scripted port. `cases/engine_agents.rs` holds the agents that name an engine.
- `crates/haarness-server/tests/engine_bridge.rs`: a real server and an engine process, for the
  token, the process marks and the routes.
- `crates/haarness-harnesses/tests/drivers.rs`: each driver against a program that speaks its
  protocol; `tests/live.rs` runs the installed engines and is ignored by default.
- `crates/haarness-tui/src/engines_tests.rs`: the terminal's screens, drawn without a terminal.
  `python3 scripts/test-engines-tmux.py` drives the built `pengby` in tmux with stand-in engines and
  a home folder of its own; `HAARNESS_ENGINES_EVIDENCE=<folder>` keeps every screen.
