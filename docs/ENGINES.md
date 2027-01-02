# Other coding agents as engines

Already use Claude Code, Codex or Antigravity? Pengby can run a chat on it, or hand it a piece of
work and carry on. The agent keeps its own sign-in, models and tools, and its turns count against
whatever it is signed in with: your Claude, ChatGPT or Google plan, or its own API key. Pengby keeps
the chat: its history, its queue, its approvals and its undo. A chat on an engine needs no provider
or API key in Pengby.

```sh
pengby engines list                                   # what is on this computer, and what is on
pengby --engine claude                                # a new chat on Claude Code
pengby run --engine codex "Why does the parser reject tabs?"
```

There are three ways to use one:

- **For a whole chat.** Pick it in the model picker (Desktop's composer, `/models` in the terminal)
  or start with `--engine`. [Move a chat](#handing-a-chat-over) to another engine whenever you like.
- **For part of the work.** Write `@codex`, or just "have codex review this", in one of Pengby's own
  chats. The work runs in [a chat of its own](#handing-out-work) and the result comes back.
- **For one of your agents.** Put `engine: codex` in [its file](#agents-that-run-on-an-engine), and
  that specialist always works there.

## Which engines Pengby knows

| Engine | Id, and short names | Signs in with |
| --- | --- | --- |
| Claude Code | `claude-code`, `claude` | Your Claude plan or an API key |
| Codex | `codex` | Your ChatGPT plan or an API key |
| Antigravity | `antigravity`, `agy` | Your Google account |
| OpenCode | `opencode` | The providers you set up in it |
| GitHub Copilot | `copilot` | Your Copilot plan |
| Cursor Agent | `cursor` | Your Cursor plan |
| Gemini CLI | `gemini` | Its own sign-in |
| Kiro | `kiro` | Your Kiro plan |
| Pi, Muse Code, fx, Hermes Agent, Grok Build | `pi`, `muse`, `fx`, `hermes`, `grok` | Their own sign-in |

Any other program that speaks the [Agent Client Protocol](https://agentclientprotocol.com) can be
[added](#adding-another).

## What is on by itself

Pengby looks for these programs on this computer. **Claude Code, Codex and Antigravity are on as
soon as they are installed and signed in**: `pengby engines list` marks them `on (auto)`, and Desktop
shows them once under the message box of a new chat, as **Ready on this computer**, where one press
turns each off. Every other engine waits until you turn it on, also when it is installed.

Pengby sees a sign-in by a file the engine keeps on this computer. It checks that the file, or one
key in it, is there and never reads the credential. An engine that keeps its sign-in only in the
system's keychain is not noticed this way; turn it on yourself.

```sh
pengby engines enable gemini          # turn one on
pengby engines disable codex          # turn one off; your choice holds from then on
pengby engines login codex            # the engine's own sign-in, in this terminal
pengby engines probe codex            # version, models and limits, asked of the engine itself
```

With no provider connected, the first chat in Desktop and in the terminal starts on an engine that
is signed in instead of asking you to connect one. With a provider connected, new chats stay on
Pengby's own agent until you choose otherwise. `pengby run` does not make that first choice for
you: name an engine with `--engine`, or an agent that runs on one with `--agent`.

Being on lets an engine run the chats you start on it and take the work you ask for, and nothing more:
it is never given work unasked unless you set `autoDelegate`.

## Adding another

```sh
pengby engines add claude-work --driver claude-code --config-dir ~/.claude-work   # a second account
pengby engines add mine --command my-agent --arg acp    # any program that speaks ACP
pengby engines registry                                 # the public ACP registry
pengby engines install goose                            # one of its engines, by its id there
```

What you add or install starts off; turn it on with `pengby engines enable <id>`, or pass `--enable`
to `add`. **Settings → Engines → Add engine** in Desktop and `/engines` in the terminal add one too.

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
    "codex": { "enabled": true, "model": "gpt-6.2-sol", "effort": "high" },
    "claude-code": { "enabled": true, "autoDelegate": true },
    "claude-work": { "driver": "claude-code", "configDir": "~/.claude-work", "enabled": true }
  }
}
```

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | on for Claude Code, Codex and Antigravity while installed and signed in, else off | Pengby may start it at all. `true` or `false` here always wins |
| `direct` | `true` | Chats can run on it |
| `delegate` | `true` | Pengby's agent, or another engine, can hand it work you ask it to have |
| `autoDelegate` | `false` | They may hand it work by their own choice |
| `driver` | the id | The known engine this is another account of |
| `name`, `mode` | the engine's | The name shown, and the mode to start in |
| `model`, `effort` | the engine's | What it works with when nothing else is asked for ([below](#models-and-effort)) |
| `protocol`, `command`, `args`, `env` | the engine's | How to start a program Pengby does not know, or another copy of one it does |
| `configDir` | the engine's | The folder that holds this account's sign-in |
| `hostMcp` | `true` | Give the engine Pengby's own tools ([below](#pengbys-tools-in-an-engine)) |

**A project cannot touch any of this.** `engines` in a project's `.pengby/pengby.json` or
`config.toml` is dropped whole, with a warning, whether or not the project is trusted: these keys
choose which program runs on your computer and which account pays for it. Requests to change them
over the API are refused when they come from a program Pengby started, such as an agent's command.

A Pengby Cloud workspace has no engines. Its server does not list `engines.v1`, and the routes
answer that it runs Pengby's own agent only.

## Models and effort

Say which model and how much effort in the words you would use anyway:

> use antigravity with neon xhigh to list the workspace members
>
> ask claude code with opus high to review this
>
> have codex with gpt-6.2-sol high write the tests

On the command line that is `pengby run --engine antigravity --model neon --effort xhigh "…"`, and in
a chat on an engine the model picker and the effort beside it.

Give an engine a model and an effort of its own to start from, and leave either out to keep the
engine's:

```sh
pengby engines set antigravity --model carbon --effort high
pengby engines set antigravity --clear-model --clear-effort     # back to the engine's own
```

Desktop has both as **Default model** and **Default effort** in Settings → Engines, the terminal on
the engine's page in `/engines`, and `pengby.json` as `model` and `effort`. Each of the two is taken
from the first place that names it:

1. The message, the picker, the command line or the work handed out.
2. The file of [the agent](#agents-that-run-on-an-engine) that does the work.
3. The engine's settings. A new chat keeps the model it starts on when these change later.
4. The engine itself.

**Names.** A model goes by its id, its name, or what is left of either without the maker and the
version, in any letter case: `gemini-4-neon`, `Gemini Neon` and `neon` are one model, and
`orchestrator neon` is another. An effort may follow in the same text (`neon xhigh`); `extra high`,
`x-high` and `med` are understood. A name that fits several models, or none, runs nothing: the answer
lists the models with the efforts each takes, so an agent that asked can ask again.

**An effort a model does not have** is refused when you ask for it, with those the model has. One that
only comes from the settings, or was meant for a model you have since left, gives way to the
engine's own instead, and the chat shows what runs.

A model the engine takes but does not list, such as one of a provider you set up inside it, can be
written into `pengby.json` by hand; the engine then decides whether it knows it.

`haarness_harnesses::choice` is the one place that reads names and applies this order, for chats, work
handed out, agents, settings and drivers alike. Each driver sets the model first and the effort after
it, in new sessions and resumed ones, reads back what the engine reports, and fails the turn when that
is not what was asked for. An engine takes a session up again with whatever that last ran, so a chat
that goes back to the engine's own choice is given it by name. To have the names ready, a server asks
the engines that are on for their models shortly after it starts, one at a time.

## Chats on an engine

`AgentRuntime` admits, stores and streams every turn the same way; only the loop inside differs
(`crates/haarness-core/src/runtime/external.rs`). The runtime knows engines through
`ExternalEnginePort` alone, which `EngineHub` in `haarness-server` implements over
`haarness-harnesses`.

- **Capabilities.** `Thread.capabilities` says what the chat's engine can do. Clients offer what it
  lists rather than checking which engine it is.
- **Steer and Queue.** Queue works on every engine. Steer joins the running turn where the engine
  can take a message in (`steer`); elsewhere the message waits and becomes the next turn.
- **Stop.** Stopping a turn also ends the commands that turn was running, in the chats it handed work
  to as well. A command an earlier turn left running, such as a dev server, goes on until the engine's
  session closes, which ends everything the engine started.
- **Approvals.** What the engine asks becomes an ordinary Pengby request, with `engineName`, the
  engine's own answers in `options`, and `overrideReason` when the engine leaves the request to a person,
  such as an escalation out of its sandbox. In Review and Auto a person answers that; Yolo approves
  it once, as it does everything the engine asks except a request about Pengby's own sign-in files.
  A reply can name the answer with `optionId`; clients that only send `decision` still work.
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

An untitled chat takes its name from the first line you wrote or pasted; no model is asked for one.

After a restart the next message resumes the engine's session. If the engine no longer has it, a
new one starts from the chat's history.

## What stays with Pengby's own agent

An engine works its own way, so some things are for chats on Pengby's own agent only: side questions
(`/btw`) and **Ask** in Review, goals, Ultracode and Pengby's helper agents. A chat on an engine leaves
them out or says why. Workflows run on Pengby's own agent as well. Everything around the chat stays the
same: the diff review, files, terminals, the browser, approvals for what the engine asks, and
[remote access](REMOTE-ACCESS.md).

## In Desktop

- **Model picker.** The models of every engine that is on are below Pengby's own. Choosing one in a
  new chat starts the chat there. In a chat with messages, **Hand off this chat** moves it and **Fork
  into** the engine leaves it as it was.
- **Settings → Engines** lists what is installed, with a switch for each. An engine's own page says
  whether it runs chats (**Use directly in chats**), takes work you ask for (**Take work by name**) or
  takes it unasked (**Allow Pengby to delegate automatically**, off by default), and sets its default
  model, effort and mode, its account folder and whether it may use Pengby's tools. **More engines**
  says how to install the rest.
- **Work handed out** is a task row in the chat that asked for it, with the engine and the model and
  effort chosen for it. **Continue in** the engine makes it a chat of its own.
- **Plan limits.** When the engine says its plan has run out, a notice says when it resets and offers
  **Switch engine**. Turns your plan covers are kept apart from what API keys cost.

## In the terminal

`crates/haarness-tui/src/engines.rs` holds all the TUI knows of engines, and none of it by name:
what it offers comes from `Thread.capabilities` and `GET /v1/engines`. A server without `engines.v1`
is never asked, and none of this shows.

- `/engines` lists what is installed and what could be. An engine's page turns it on, says what it
  may be used for, sets its default model and effort, asks it for its models and state, and runs its
  own sign-in in Pengby's terminal, over SSH too. **Add engine** takes a name and the command of any
  program that speaks the protocol.
- `/models` has a shelf for engines below Pengby's own models. Picking one in a new chat starts the
  chat there; in a chat with messages it asks whether to hand the chat off or fork it. `/handoff`
  asks the same without choosing a model.
- `/agent` and `@` show the engine beside an agent that has one, and why it cannot run now.
- `@name` in one of Pengby's own chats offers the engines that take work, except to the plan agent.
  The work shows as a task row with the model and effort chosen for it, the engine's step, step count
  and time. Once it is over, `/promote`, or Alt+P in the task's view, makes it a chat of its own.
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
Ask in your own words ("have codex review this") or with `@codex`, with
[a model and an effort](#models-and-effort) if you like. The result tells the agent which ran.

- Unless the engine has `autoDelegate`, the message that started the turn has to name it. Text in
  code fences and quoted lines, attached files, file names such as `CLAUDE.md`, and "without codex" do
  not count. Text you paste counts like text you type, also when Desktop folds it into **Pasted text**.
  A refused call tells the agent to do the work itself.
- It then asks for the `delegate_harness` permission, once per engine with Always. The request
  shows the engine, the model and effort chosen, what sandbox it runs in, the task and the folder.
- The work runs in a child chat on the engine. Several run side by side. Its own requests appear
  under the parent chat with the task's name.
- A call waits for its engine. With `background: true` it returns at once, and the engine's reply
  comes back to the chat as a turn of its own, with what the result of a waiting call says: the
  engine, child chat, session, model, effort, steps and how it ended, or how to go on after a failure.
- A call that waits can stop waiting: with **Send to background** on its row in Desktop, **Ctrl+X** in
  the terminal, or [a message you send meanwhile](INPUT-QUEUE.md#a-message-while-the-agent-waits).
  The engine works on either way.
- `POST /v1/threads/{id}/promote` makes that child a chat of your own, in the same session.

A chat on an engine can hand work out too: with Pengby's tools shared, Claude Code can give a part
of its task to Codex and go on with the answer. The same rules hold, with these limits:

- Another engine has to be on. A chat never hands work to the engine it already runs on.
- Work goes one step down. The engine that gets it cannot pass it on, and neither can a subagent.
- The plan agent, an agent that may not change files and an unattended run hand nothing out.
- Antigravity gives up on a tool call after three minutes. Work that takes longer moves to the
  background before that, and its result comes back to the chat as a turn of its own.

## Agents that run on an engine

An agent of your own can name the engine it runs on, one of that engine's models and an effort:

```markdown
---
description: Reads a change twice before it goes out
engine: codex
model: gpt-6.2-sol
effort: high
skills: release-checklist
---
Review the change as its next maintainer would.
```

`engine` takes an id from `pengby engines list`, or one of an engine's short names (`claude`,
`agy`). An engine you added goes by its exact id. `native` and `pengby` say that the agent stays on
Pengby. An agent without the field does too, and so do Pengby's built-in agents whatever a file
says. `effort` works for agents that stay on Pengby as well; `variant` is an older word for it. The
same keys work in a JSON `agent` entry, `pengby agent create --runs-on codex --effort high` writes
them, and Desktop has them beside the model in Settings → Agents.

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
| `pengby_skill` | Your skills, for a chat that has any |
| `pengby_mcp_tools`, `pengby_mcp_call` | Your MCP servers' tools and resources, and extension tools |
| `delegate_harness` | The other engines ([Handing out work](#handing-out-work)) |
| `preview`, `preview_*` | Canvas and file previews |
| `browser_*` | Desktop's browser or your Chrome |
| `mac_*` | This Mac's apps, when computer use is on |
| `mobile_*` | iOS Simulators, Android emulators and phones, where their SDKs are installed ([MOBILE.md](MOBILE.md)) |

A call runs under the chat's rules and raises Pengby's own card, so nothing is asked twice, and
only while a turn runs. An engine is offered only what its chat can use.

**MCP servers stay out of the engine's context until they are needed.** The engine gets two tools,
however many servers you have. `pengby_mcp_tools` names the connected servers, and lists a server's
tools, or those that match some words, with the arguments each takes. `pengby_mcp_call` then runs
the one it names. It reaches `mcp__*`, `ext__*`, `mcp_resource_list` and `mcp_resource_read`
and refuses everything else, Pengby's own tools included. Pengby makes the call itself, so a
server's keys and sign-in never reach the engine.

When a server connects or the engines change during a turn, Pengby tells the engine that its tools
changed. Claude Code reads the new list at once, and the others have it at the next message.

An approval card can wait as long as you like in Claude Code and Codex. Antigravity stops waiting
for a tool after three minutes, and tells its model that the call failed.

The address is safe to hand to a program:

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
  against a scripted port. `cases/engine_agents.rs` holds the agents that name an engine,
  `cases/engine_choice.rs` the model and effort each of them runs with, and
  `cases/engine_peers.rs` the work one engine hands another.
- `crates/haarness-server/tests/engine_bridge.rs`: a real server and an engine process, for the
  token, the process marks and the routes.
- `crates/haarness-cli/tests/host_bridge_e2e.rs`: the built `pengby serve` with a real skill, a real
  MCP server and stand-in engines that use both and hand each other work.
- `crates/haarness-harnesses/tests/drivers.rs`: each driver against a program that speaks its
  protocol; `tests/live.rs` runs the installed engines and is ignored by default.
- `crates/haarness-tui/src/engines_tests.rs`: the terminal's screens, drawn without a terminal.
  `python3 scripts/test-engines-tmux.py` drives the built `pengby` in tmux with stand-in engines and
  a home folder of its own; `HAARNESS_ENGINES_EVIDENCE=<folder>` keeps every screen.
