# Pengby engineering docs

These pages explain how Pengby works and how to change it. **To learn to use Pengby, start with
the user guides at <https://pengby.com/docs>**; where a page here covers the same ground, it links
to the guide at the top and adds the engineering detail.

New to the code? Read the [README](../README.md) quick start and the [reference](REFERENCE.md), then
[CONTRIBUTING.md](../CONTRIBUTING.md) and the [build and run skill](../.skills/pengby-build-run/SKILL.md).

## Start here

| You want to | Read |
| --- | --- |
| Use Claude Code, Codex, Antigravity or another agent you already have | [Engines](ENGINES.md) |
| Work in the desktop app | [Pengby Desktop](DESKTOP.md) |
| Work in the terminal | [Terminal UI](REFERENCE.md#terminal-ui) |
| Look up a command, flag or setting | [Reference](REFERENCE.md) |
| Use Pengby inside your editor | [VS Code, Cursor and Windsurf](IDE.md); [Agent Client Protocol](ACP.md) for others |
| Reach your computer from your phone or another computer | [Remote computers](REMOTE-ACCESS.md) |
| Decide what Pengby may do without asking | [Automatic approvals](AUTO-APPROVALS.md), [permissions](PERMISSIONS-AND-EXECUTION.md) |

## Using Pengby

- [Automatic approvals](AUTO-APPROVALS.md): Review, Auto and Yolo, the per-chat approval mode the server keeps, and Auto's reviewer model.
- [Browser alongside chat](BROWSER.md): Desktop's built-in browser and the user's Chrome, choosing between them, agent control, site permissions, local and remote networking.
- [Computer use](COMPUTER-USE.md): agents operating this Mac's apps from screenshots and Accessibility, approvals and app rules, the bar with Pause and Stop, and the native helper.
- [Canvas and file previews](CANVAS-PREVIEW.md): interactive HTML and file previews in Desktop, saved versions, compare and restore.
- [Pengby Desktop](DESKTOP.md): first run, where things live, how each surface behaves, and Desktop development and packaging.
- [Desktop notifications](DESKTOP-NOTIFICATIONS.md): notifications that open the chat that finished or needs an answer.
- [Other coding agents as engines](ENGINES.md): chats on Claude Code, Codex, Antigravity and any ACP agent, which of them are on by themselves, handing them work, agents that name an engine, moving a chat between engines, and the tools Pengby gives them.
- [Local models](LOCAL-MODELS.md): downloading open models and running them on your own computers with Pengby Model Runner, from every client.
- [VS Code, Cursor and Windsurf](IDE.md): `pengby ide install`, the chat beside the code, sending a selection or a file's errors, how the extension finds the server, building and packaging it.
- [Mobile simulators and phones](MOBILE.md): agents starting iOS Simulators and Android emulators, installing and operating apps, screenshots and logs, approvals and permission rules.
- [Extensions](EXTENSIONS.md): TypeScript and JavaScript extensions that add tools and hooks, trust and installation.
- [Sign in to Pengby](PENGBY-ACCOUNT.md): the Pengby account in the CLI, TUI and Desktop, Cloud models, agents and workspaces, billing commands, development sign-in.
- [Steer and Queue](INPUT-QUEUE.md): correcting work in progress versus queuing the next task, in both apps and the API.
- [Cross-project analytics](INSIGHTS.md): `pengby stats` and `pengby insights`, and how they count.
- [Reviewing large changesets](LARGE-DIFF-REVIEW.md): how Desktop and the API page through very large diffs.
- [Marketplace and capabilities](MARKETPLACE.md): `pengby marketplace` and `pengby capability`, verified installs, receipts, and turning installed resources on and off.
- [Configuration profiles](PROFILES.md): save, inspect, restore and share portable configuration archives.
- [Prompt files](PROMPT-FILES.md): replace or add to the built-in prompts from the global or system folder, and `pengby prompt`.
- [Remote computers through Pengby Cloud](REMOTE-ACCESS.md): reach your own machine from Cloud web, the API and the SDKs, and why sharing pauses while approvals are on Yolo.
- [Pengby Router](ROUTER.md): connect a self-hosted router from Desktop, the TUI or the CLI.
- [Schedules](SCHEDULES.md): `pengby schedule`, how schedules are registered with launchd, systemd and Task Scheduler, and what an unattended run does.
- [Side questions with `/btw`](SIDE-QUESTIONS.md): ask about a chat without adding to it, with images in Desktop's side chat.
- [TUI message browser](TUI-MESSAGES.md): find, copy, reuse or fork at an earlier message (Alt+M, `/messages`), and move between messages (Alt+Up/Down).
- [API keys across clients](UNIFIED-API-KEYS.md): one `PENGBY_API_KEY` for the CLI, Desktop and the SDKs.
- [Usage statistics](USAGE-STATISTICS.md): what the daily summary contains, when it is sent, and how to turn it off.
- [Dynamic workflows](WORKFLOWS.md): writing and running JavaScript/TypeScript workflows, their APIs and trust boundary.

## Reference

- [Pengby reference](REFERENCE.md): the long-form tour — command examples, servers and clients, worktrees, the terminal UI, agents and workflows, schedules, plugins, skills and MCP, providers and the full configuration.
- [Server API v1](API.md): authentication, every resource group, events and capabilities.
- [Agent Client Protocol](ACP.md): `pengby acp`, Pengby inside your editor (other ACP agents inside Pengby are [engines](ENGINES.md)) — the messages it handles, sessions, prompts, MCP and approvals, and its tests.
- [Configuration and resource scopes](CONFIGURATION-SCOPES.md): where configuration, credentials and data live, precedence, instruction files, lifecycle hooks.
- [Model catalogs](MODELS.md): live discovery, fallback catalogs, per-model metadata and update history.
- [Observability](OBSERVABILITY.md): logs, `pengby logs`, and opt-in OpenTelemetry tracing, with the span and privacy contract.
- [Permissions and execution settings](PERMISSIONS-AND-EXECUTION.md): what an approval remembers, execution budgets, secret files, MCP resources, browser and Chrome approvals.
- [Supported languages](../locales/README.md): the 17 interface catalogs and translation rules.
- [SDKs](../sdks/README.md): the generated [TypeScript](../sdks/typescript/README.md) and [Python](../sdks/python/README.md) SDKs and how they are tested.
- [Bundled ripgrep](../vendor/ripgrep/README.md): the embedded `rg` and how it is verified.

## Architecture and development

- [Architecture](ARCHITECTURE.md): crate dependency rules, runtime invariants and the native boundary.
- [Terminal UI internals](TUI.md): the TUI's crates and modules, the files it keeps, and how it is tested headless and in tmux.
- [Projects, worktrees and chats](DESKTOP-PROJECT-MODEL.md): Desktop's project model, routing and remote hosts.
- [Pengby for Chrome](CHROME-EXTENSION.md): the Chrome extension, its native host bridge and protocols, setup and data layout, tests, packaging and Web Store publishing. Working on it: [apps/browser-extension](../apps/browser-extension/README.md) and the shared [browser driver](../packages/browser-driver/README.md).
- [Desktop streaming Markdown](STREAMING-MARKDOWN.md): how replies render incrementally without reflowing.
- [Keeping local builds small](BUILD-STORAGE.md): Rust build settings and safe cache cleanup.
- [Desktop UX brief](DESKTOP-UX-ENGINEER-BRIEF.md): the brief given to UI/UX passes on Desktop.
- [Brand assets](../brand/README.md): the logo, wordmark and app icons, and how they are generated.
- Skills for development work: [build and run](../.skills/pengby-build-run/SKILL.md),
  [releases](../skills/pengby-release/SKILL.md), and the testing skills in [`skills/`](../skills/)
  (Cloud workspaces and schedules, remote access, the marketplace, SDKs, billing, storage, sign-in, email).

## Records

[Engineering records](records/README.md) are dated verification reports, fix write-ups and
model-support audits. They describe the code at the time they were written and are not kept up to
date; the pages above are.

## Find a feature

| Feature | Engineering docs |
| --- | --- |
| Install, upgrade, release | [Install options](REFERENCE.md#install-options), [Desktop packaging](DESKTOP.md#package-and-launch), [release skill](../skills/pengby-release/SKILL.md) |
| Servers, `serve`, `attach`, `run` | [Servers and clients](REFERENCE.md#servers-and-clients), [API](API.md), [Architecture](ARCHITECTURE.md) |
| Terminal UI | [Terminal UI](REFERENCE.md#terminal-ui), [TUI internals](TUI.md), [message browser](TUI-MESSAGES.md), [`/btw`](SIDE-QUESTIONS.md), [Steer and Queue](INPUT-QUEUE.md) |
| Desktop | [Desktop](DESKTOP.md), [projects](DESKTOP-PROJECT-MODEL.md), [previews](CANVAS-PREVIEW.md), [browser](BROWSER.md), [notifications](DESKTOP-NOTIFICATIONS.md), [large diffs](LARGE-DIFF-REVIEW.md) |
| Review, Ask about a diff | [Review](DESKTOP.md#project-tools), [`/diff` in the terminal](REFERENCE.md#terminal-ui), [large diffs](LARGE-DIFF-REVIEW.md) |
| Quick entry, terminal find, dictation | [Quick entry and find](DESKTOP.md#project-tools), [dictation](DESKTOP.md#the-conversation) |
| Editors | [ACP](ACP.md) |
| Providers, sign-in, models | [Providers](REFERENCE.md#providers), [model catalogs](MODELS.md), [Pengby account](PENGBY-ACCOUNT.md), [API keys](UNIFIED-API-KEYS.md), [Router](ROUTER.md) |
| Approvals and permissions | [Automatic approvals](AUTO-APPROVALS.md), [permissions](PERMISSIONS-AND-EXECUTION.md) |
| Configuration, instructions, hooks | [Configuration](REFERENCE.md#configuration), [scopes](CONFIGURATION-SCOPES.md), [lifecycle hooks](CONFIGURATION-SCOPES.md#lifecycle-hooks), [prompt files](PROMPT-FILES.md), [profiles](PROFILES.md) |
| MCP servers | [MCP in the reference](REFERENCE.md#plugins-skills-and-tools), [servers that ask you](REFERENCE.md#mcp-servers-that-ask-you), [MCP resources](PERMISSIONS-AND-EXECUTION.md#mcp-resources), [MCP App pages](DESKTOP.md#mcp-app-pages), [API](API.md) |
| Skills, agents, commands, plugins | [Plugins, skills and tools](REFERENCE.md#plugins-skills-and-tools), [scopes](CONFIGURATION-SCOPES.md), [marketplace](MARKETPLACE.md) |
| Extensions | [Extensions](EXTENSIONS.md) |
| Language servers | [Limits and recovery](CONFIGURATION-SCOPES.md#recovery-and-language-server-limits), [configuration](REFERENCE.md#configuration) |
| Subagents, goals, workflows | [Agents, goals and workflows](REFERENCE.md#agents-goals-and-workflows), [workflows](WORKFLOWS.md) |
| Claude Code, Codex and other engines | [Engines](ENGINES.md), [agents that name one](ENGINES.md#agents-that-run-on-an-engine), [handing a chat over](ENGINES.md#handing-a-chat-over) |
| Open models on your own computers | [Local models](LOCAL-MODELS.md) |
| Schedules | [Schedules](SCHEDULES.md) |
| Worktrees and chats | [Worktrees](REFERENCE.md#worktrees), [projects](DESKTOP-PROJECT-MODEL.md), [command examples](REFERENCE.md#command-examples) |
| Your Chrome | [Pengby for Chrome](CHROME-EXTENSION.md), [browser](BROWSER.md) |
| Pengby Cloud and remote access | [Pengby account](PENGBY-ACCOUNT.md), [remote computers](REMOTE-ACCESS.md), [the pause on Yolo](REMOTE-ACCESS.md#approvals-on-yolo-pause-sharing) |
| Statistics and logs | [Insights](INSIGHTS.md), [usage statistics](USAGE-STATISTICS.md), [observability](OBSERVABILITY.md) |
| SDKs | [SDKs](../sdks/README.md), [API](API.md) |
