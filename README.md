<p align="center">
  <a href="https://pengby.com">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.png">
      <img alt="Pengby Agent — open-source AI agent." src=".github/assets/banner-light.png" width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <a href="https://pengby.com"><b>Website</b></a>&nbsp;&nbsp;·&nbsp;&nbsp;<a href="https://pengby.com/docs"><b>User guides</b></a>&nbsp;&nbsp;·&nbsp;&nbsp;<a href="#install"><b>Install</b></a>&nbsp;&nbsp;·&nbsp;&nbsp;<a href="docs/README.md"><b>Engineering docs</b></a>&nbsp;&nbsp;·&nbsp;&nbsp;<a href="CONTRIBUTING.md"><b>Contributing</b></a>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/license-Apache_2.0-f59252?style=flat-square&labelColor=161c2a"></a>
  <img alt="Platforms: macOS, Linux, Windows" src="https://img.shields.io/badge/macOS_·_Linux_·_Windows-e8edf5?style=flat-square&labelColor=161c2a&label=runs%20on">
  <img alt="Written in Rust" src="https://img.shields.io/badge/Rust-1.94-e8edf5?style=flat-square&labelColor=161c2a&logo=rust&logoColor=e8edf5">
  <a href="locales/README.md"><img alt="17 interface languages" src="https://img.shields.io/badge/languages-17-e8edf5?style=flat-square&labelColor=161c2a"></a>
</p>

**Pengby Agent is an open-source AI agent for code, research and everyday work, with any model.** Bring
your ChatGPT or GitHub Copilot plan, a key for Claude, GPT, Gemini and more, or a model on your own
machine. It keeps a memory, learns new skills, works in your Chrome, goes through your files,
runs on a schedule, and reads, changes and tests your code, and it shows every step. The same agent is in
your terminal, on your desktop, in your editor, in scripts and on your phone, and keeps going in
[Pengby Cloud](https://pengby.com) when you close the lid.

A local server owns every chat, turn and tool call and keeps them durable: closing a window or losing a
connection never stops the work, and every client sees the same chats. The CLI, server and terminal UI
are one Rust executable.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/desktop-dark.png">
    <img alt="Pengby Desktop: a finished chat that read the code, edited it with a reviewed diff and ran the tests" src=".github/assets/desktop-light.png" width="100%">
  </picture>
</p>

## Why Pengby Agent

<table>
<tr>
<td width="50%" valign="top">

**One agent, every screen.** The terminal UI, Desktop, your editor (through the Agent Client Protocol),
scripts, the SDKs and Pengby Cloud are all clients of the same server, with the same tools and rules.

</td>
<td width="50%" valign="top">

**Any model you already use.** Sign in with ChatGPT, GitHub Copilot or xAI, bring keys for OpenAI,
Anthropic, Gemini, OpenRouter and dozens more, run open models locally with
[Pengby Model Runner](docs/LOCAL-MODELS.md), Ollama or LM Studio, or use one Pengby account.

</td>
</tr>
<tr>
<td valign="top">

**You stay in charge.** Each chat is in Review or Auto. Rules are plain text you can read, and every
file read, command run and edit sits in the transcript, in order, with what it cost.

</td>
<td valign="top">

**More than code.** Research with sources, tasks in your own signed-in Chrome, documents and files. A
chat needs no project: with no folder chosen, it works in one of its own.

</td>
</tr>
<tr>
<td valign="top">

**It remembers and learns.** Memory keeps what matters about a project for later chats, and Agent Skills
teach it how you want a job done.

</td>
<td valign="top">

**Built to finish the job.** Plans, persistent goals, helper agents that run in parallel, JavaScript
and TypeScript workflows, and schedules registered with your operating system.

</td>
</tr>
<tr>
<td valign="top">

**Extensible all the way down.** MCP servers over stdio, HTTP and SSE with OAuth, Agent Skills,
plugins and marketplaces, custom agents and slash commands, lifecycle hooks, TypeScript extensions.

</td>
<td valign="top">

**Durable by design.** Every chat, step and tool call is saved as it happens. Close the window or lose
the connection and the work carries on; after a crash, Pengby keeps what was done and never re-runs a
command or an edit on its own.

</td>
</tr>
</table>

## Install

One command installs the CLI and terminal UI, then the Desktop app. It checks each download's
SHA-256 before it replaces anything, and needs no administrator rights.

**macOS and Linux**

```sh
curl -fsSL https://pengby.com/install.sh | sh                      # CLI, terminal UI and Desktop
curl -fsSL https://pengby.com/install.sh | sh -s -- --no-desktop   # CLI and terminal UI only
```

**Windows** (PowerShell)

```powershell
irm https://pengby.com/install.ps1 | iex                                   # CLI, terminal UI and Desktop
$env:PENGBY_NO_DESKTOP='1'; irm https://pengby.com/install.ps1 | iex        # CLI and terminal UI only
```

<table>
<tr><th></th><th>macOS</th><th>Linux</th><th>Windows</th></tr>
<tr><td><b>CLI</b></td><td><code>~/.local/bin/pengby</code></td><td><code>~/.local/bin/pengby</code></td><td><code>%LOCALAPPDATA%\Pengby\bin</code>, added to your PATH</td></tr>
<tr><td><b>Desktop</b></td><td><code>/Applications/Pengby.app</code> (<code>~/Applications</code> if that is not writable)</td><td>AppImage with a <code>pengby-desktop</code> command and a menu entry (only with a graphical session)</td><td>Its setup wizard, then the Start menu</td></tr>
<tr><td><b>Downloads</b></td><td><code>.dmg</code> · <code>.zip</code></td><td><code>.AppImage</code> · <code>.deb</code></td><td><code>.exe</code></td></tr>
<tr><td><b>Runs on</b></td><td>Apple silicon and Intel</td><td>x64 and ARM64; CLI on glibc 2.17+, Desktop on GTK 3 desktops such as Ubuntu 20.04+</td><td>x64 and ARM64, Windows 10 and 11</td></tr>
</table>

Pengby Router, the OpenAI-compatible model router you run yourself, installs the same way into the CLI's
folder: `curl -fsSL https://pengby.com/install-router.sh | sh`, or `irm https://pengby.com/install-router.ps1 | iex`
on Windows ([Connect Pengby Router](docs/ROUTER.md#install-the-router)).

Pengby Model Runner, the Rust runner for local and clustered open models (native MLX on Apple silicon,
GGML on CUDA/Vulkan/CPU, and GPU rack workers), installs with
`curl -fsSL https://pengby.com/install-runner.sh | sh` (or `irm https://pengby.com/install-runner.ps1 | iex`
on Windows) and integrates directly into the CLI (`pengby runner`), TUI (`/local-models`) and Desktop
([Local models](docs/LOCAL-MODELS.md)).

On Debian and Ubuntu you can also install Desktop system-wide from the
[download page](https://pengby.com/download): `sudo apt install ./Pengby-<version>-linux-x64.deb`.
Afterwards, `pengby desktop` opens Desktop (installing it first if you skipped it), `pengby doctor`
checks the install and `pengby upgrade` installs a newer CLI. Preview builds, pinned versions and
other options: [Install Pengby](https://pengby.com/docs/start/install).

Pengby used to be called Haarness. An existing install upgrades in place and keeps its settings, chats
and sign-ins, and the `haarness` command goes on working
([what carries over](docs/REFERENCE.md#coming-from-haarness)).

## Quick start

**1. Connect a provider.**

```sh
cd your-project
pengby
```

With nothing connected, the terminal UI opens on **Connect a provider**: choose **Pengby Cloud**,
sign in with a ChatGPT, GitHub Copilot or xAI subscription, or paste an API key for OpenAI,
Anthropic, Google Gemini, OpenRouter or any other provider in the list. A running Ollama or LM Studio
is detected without this step, and `/connect` opens the same picker later. From a shell instead:

```sh
pengby login                # Pengby Cloud account (--device on a machine without a browser)
pengby auth login openai    # ChatGPT Plus/Pro in the browser (--method headless for a code)
pengby auth set anthropic   # asks for an API key; a piped key works too
```

Provider variables such as `OPENAI_API_KEY` and `ANTHROPIC_API_KEY` work as well. Full guide:
[Connect a provider](https://pengby.com/docs/start/connect-a-provider).

**2. Ask for something.** Type your request at **Ask anything…** and press Enter. `/` lists commands,
`@` attaches files or hands work to an agent, and `!` runs a shell command. Quitting leaves running
work on the server; `pengby -c` continues the last chat. Full guide:
[Your first chat](https://pengby.com/docs/start/first-session).

Desktop opens ready to chat: the **Welcome to Pengby Agent** dialog connects Pengby Cloud or a
provider, then type in the message box and press Enter. A chat with **No folder** works in a folder
of its own under **This computer**; pick a project in the message box's folder chip (or **Open
folder…**) to work in your code instead. See the
[Desktop first run](docs/DESKTOP.md#first-run) and the full guide,
[Install and first run](https://pengby.com/docs/desktop/install).

**3. Script it.**

```sh
pengby run "Summarize what this project does"
git diff | pengby run "Review this change"
pengby run -m anthropic/claude-sonnet-5-6 --file ./brief.pdf "Check the code against this brief"
pengby run --format json "List the open TODOs"   # newline-delimited JSON records
```

With no terminal to ask at (a script, CI), a permission request stops the run and names what was
asked: allow it with a permission rule, let Auto's reviewer answer with `--auto`, or pass `--yolo`
where the damage is bounded. Exit codes, JSON records and Ctrl-C:
[Run a prompt from a script or CI](https://pengby.com/docs/cli/headless-runs).

## Everywhere you work

| Surface | What you get |
| --- | --- |
| **Terminal UI** | A quiet, keyboard-first interface: activity rows, inline diffs, approvals, tabs, workspace terminals and 17 languages. `pengby` |
| **Desktop** | macOS, Windows and Linux: streaming chats, diff review, a file editor, terminals and a built-in browser. [Desktop guide](docs/DESKTOP.md) |
| **Scripts and CI** | `pengby run` with text or JSON output, permission rules instead of prompts. [Reference](docs/REFERENCE.md#command-examples) |
| **Your editor** | `pengby acp` speaks the Agent Client Protocol, with durable sessions visible everywhere. [Set it up](https://pengby.com/docs/server/acp) |
| **Your Chrome** | Pengby for Chrome lets agents use your own signed-in Chrome; every site asks in each chat. [Use your Chrome](https://pengby.com/docs/desktop/use-your-chrome) |
| **Your product** | A versioned `/v1` server API with generated TypeScript and Python SDKs. [API](docs/API.md) · [SDKs](sdks/README.md) |
| **Pengby Cloud** | Workspaces that keep running, schedules, remote control of your own computers, one account for every model. [pengby.com](https://pengby.com) |
| **Your phone** | Follow chats on your own computers and in Cloud, and approve or answer from the Lock Screen or a notification. [Pengby for iPhone](https://pengby.com/product/ios) · [Pengby for Android](https://pengby.com/product/android) |

<p align="center">
  <img alt="The Pengby terminal UI after a finished chat" src=".github/assets/tui.png" width="100%">
</p>

## Approvals

> [!IMPORTANT]
> Pengby permissions are application-level policy, not an operating-system sandbox. Review
> approval prompts before allowing tools to operate.

Each chat is in **Review**, **Auto** (the default) or **Yolo**, kept on the server so every client
agrees: **Ctrl+Y** in the TUI or the approvals pill in Desktop's composer switches the open chat. In
Review, edits and commands inside the project run without asking; Pengby asks before it uses files
outside the project, reads secrets such as `.env`, switches agents or generates paid media, and
wherever your own rules say to ask. In Auto, a reviewer model answers those requests: it approves
routine ones once, blocks risky ones with a reason the agent reads, and leaves the rest to you with a
short note; an ask you configured for a specific command or path still comes to you. In Yolo, every
one of those requests is approved once without asking, and the chat shows it in red. In every mode,
deny rules hold and some requests always come to a person: Pengby Cloud actions that spend money or
delete something, edits of Pengby's own configuration, and websites in your own Chrome. See
[automatic approvals](docs/AUTO-APPROVALS.md) and [permissions](docs/PERMISSIONS-AND-EXECUTION.md).

| Key | Answer |
| --- | --- |
| `y` / `n` | **Allow once** / **Reject** |
| `a` | **Always** — every chat on this server, until the server stops |
| `w` / `r` | **This folder** / **Repository** — saved, so they still apply after a restart |
| `u` | **Once + Auto** — allow this one and switch the chat to Auto |

`a`, `w`, `r` and `u` first show what they grant; Enter or the same key again confirms. An "always"
answer saves the rule shown on the card, which is a pattern: approving `rm -rf build` allows every `rm`
command. See [Permissions and approvals](https://pengby.com/docs/security/permissions).

**Use your Chrome.** Agents can also work in your own Google Chrome, signed in as you, through the
Pengby for Chrome extension: set it up with `/chrome` in the TUI, **Settings → Browser → Chrome** in
Desktop, or `pengby browser setup`. Each new site asks in each chat (**Allow in Chrome**: `a` allows it
in this chat), and Auto, `--yolo`, hooks and permission rules never answer for you. See
[Use your Chrome](https://pengby.com/docs/desktop/use-your-chrome).

**Use this Mac.** On macOS, agents can see the screen and work in native apps with computer use: turn it
on with **Settings → Computer use** in Desktop, `/mac` in the TUI, or `pengby mac on`. The agent works in
its app behind your window while you keep using yours. Each app asks once per chat
(**Allow in this chat**, or in a chat in Auto its reviewer when it is on) unless you allow it, and a strip along the top
edge of the screen offers Pause and Stop. See [Computer use](docs/COMPUTER-USE.md).

## Usage statistics

Usage statistics are on by default. A running Pengby server sends Pengby Cloud its first report
once there is activity, then about every six hours, and one more right after you sign in to Pengby
Cloud. A report sums up each of the last seven days: counts of chats and turns (completed, failed,
interrupted, run by subagents or by schedules), tokens and estimated cost overall and per model, tool
calls and errors per built-in tool, and files changed with lines added and removed. Only providers,
models and tools that Pengby ships are named; anything else is counted as `custom`, `other`, `local`
or `mcp`. The summary also carries a random installation id, the app version, the OS and the CPU type,
and **never** prompts, answers, code, file names, paths or titles. It is linked to your Pengby
account when you are signed in and anonymous otherwise.

Turn it off in Desktop **Settings → General → Share usage statistics**, with `/usage-statistics` in the
TUI, `pengby telemetry off`, `PENGBY_TELEMETRY=0` or `DO_NOT_TRACK=1`. `pengby telemetry preview`
shows exactly what is sent. See [Usage statistics](docs/USAGE-STATISTICS.md).

## Build from source

You need the toolchain pinned in `rust-toolchain.toml` (rustup installs it on first use). Builds are
offline: OpenTUI and ripgrep are vendored, so you need no Bun, Node.js, Zig or separate `rg`.

```sh
cargo build --release
./target/release/pengby doctor
./target/release/pengby
```

Desktop lives in `apps/desktop` and needs Node.js 22+:

```sh
npm run desktop:install
npm run desktop:dev
```

`./scripts/test-all.sh` is the full gate: formatting, crate boundaries, Clippy, the workspace tests, a
release build, and end-to-end plugin, extension, attach, terminal and TUI flows driven in tmux (these
also need Python 3, tmux and Bun). See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks each kind of
change needs.

## Repository layout

```text
crates/            the Rust workspace — core state machine, server, providers, MCP, TUI, store, CLI
apps/desktop/      Pengby Desktop (Electron + SolidJS)
apps/browser-extension/   Pengby for Chrome (MV3)
packages/browser-driver/  the CDP page driver Desktop and the extension share
sdks/              generated TypeScript and Python SDKs for the /v1 API
locales/           17 interface catalogs shared by the TUI and Desktop
skills/            Agent Skills that test, configure and release Pengby
scripts/           the full gate, end-to-end and release scripts
docs/              engineering docs, the reference and dated records
brand/             the logo, wordmark and app icons
```

`haarness-core` owns the agent state machine and its ports and cannot depend on HTTP, SQLite, provider
DTOs, MCP SDK types, CLI parsing or OpenTUI; outer crates implement those ports, and `cargo run -p xtask
-- architecture` enforces it. See [Architecture](docs/ARCHITECTURE.md).

## Documentation

- **[User guides](https://pengby.com/docs)** — install, first chat, providers, Desktop, CLI, security.
- **[Reference](docs/REFERENCE.md)** — every command family, servers and clients, worktrees, the TUI,
  agents and workflows, schedules, plugins, providers and the full configuration.
- **[Engineering docs](docs/README.md)** — behaviour in detail, the [server API](docs/API.md),
  [ACP](docs/ACP.md), [configuration scopes and hooks](docs/CONFIGURATION-SCOPES.md),
  [schedules](docs/SCHEDULES.md), the [marketplace](docs/MARKETPLACE.md), how the
  [terminal UI](docs/TUI.md) is built, and dated records.

## The Pengby family

| Repository | What it is |
| --- | --- |
| **[pengby](https://github.com/pengby-ai/pengby)** | This repository: Pengby Agent, with Pengby CLI, Pengby Desktop, Pengby for Chrome, the server and the SDKs. Apache 2.0. |
| **[pengby-runner](https://github.com/pengby-ai/pengby-runner)** | Pengby Model Runner: one Rust binary to run open models on Apple silicon (native MLX), Linux GPUs (GGML CUDA/Vulkan), server racks and multi-node clusters. Apache 2.0. |
| **[pengby-router](https://github.com/pengby-ai/pengby-router)** | Pengby Router: a stateless, OpenAI-compatible model router you can host yourself. MIT. |

[Pengby Cloud](https://pengby.com/product/cloud) is the hosted service at pengby.com. Pengby for
[iPhone and iPad](https://apps.apple.com/app/haarness/id6824975500) is free on the App Store, and [Android](https://pengby.com/product/android) is coming soon.

## Contributing

Contributions are welcome — read [CONTRIBUTING.md](CONTRIBUTING.md) first. Everyone taking part is
expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately as
described in [SECURITY.md](SECURITY.md); see [SUPPORT.md](SUPPORT.md) for where to ask for help.

## License

Pengby is licensed under the [Apache License, Version 2.0](LICENSE). Bundled third-party components
keep their own licenses; see [NOTICE](NOTICE). The Pengby name and logo are not covered by the
license — see [TRADEMARKS.md](TRADEMARKS.md).
