# Local models

Pengby Model Runner downloads open models and runs them on your own computers, with no account and
no API key. It is a program of its own, `pengby-runner`, and every Pengby client can start it, fill it
and use its models: the command line, the terminal UI, Desktop, the server API and the SDKs.

Its models are those of the provider `pengby-runner`, so a chat takes one like any other model:

```sh
pengby runner install                 # shows the install command, and runs it once you agree
pengby runner pull qwen3:4b           # starts the runner if needed, and follows the download
pengby run -m pengby-runner/qwen3:4b "Which tests cover the login page?"
```

Nothing has to be configured. A running Pengby notices by itself when the runner starts, stops or gains
a model, and its models come and go in every model list.

## On the command line

| Command | What it does |
| --- | --- |
| `pengby runner status [--json]` | Whether it runs, its address, the computer, its engine, and how many models and paired computers it has |
| `pengby runner start`, `stop` | Starts it and waits until it answers; stops it once it has finished its replies |
| `pengby runner catalog [--json]` | The models of the Pengby Model Hub: size, files, what each can do and how it would run here |
| `pengby runner pull <model> [--format gguf\|mlx]` | Downloads a model, with its progress until the model is ready. The runner picks the format that suits the computer unless you name one |
| `pengby runner ls [--json]` | The models on this computer, and which are in memory |
| `pengby runner unload <model>`, `rm <model> [--format gguf\|mlx]` | Frees a model's memory and keeps its files; deletes it, or only its files in one format |
| `pengby runner engine [auto\|mlx\|ggml\|rack]` | Shows or changes the engine. `auto` picks one for each model |
| `pengby runner cluster [--json]` | The computers paired with this one |
| `pengby runner open [--print]` | Opens the runner's dashboard, or prints its address |
| `pengby runner install [--yes]` | Prints the install command for this system and, on a terminal, asks whether to run it: `sh` runs it on macOS and Linux, PowerShell on Windows |

An agent may look, but not change anything: the commands that start, stop, download, delete or switch
refuse when a program Pengby started runs them.

## In the terminal

`/local-models` (or `/runner`) opens the runner's page: its state, the computer and its paired
computers, the downloads under way, the models on the computer and those of the hub. Type to filter.
Enter on a model here gives the open chat that model; Enter on one of the hub downloads it, and its row
shows how far it is. → opens a model's own page, to unload, delete or cancel. `/local-models <words>`
opens the page filtered.

## In Desktop

Settings → Local models has the same: Start and Stop, the engine, the dashboard, the models on the
computer with **Use model**, and the hub with a search and downloads. A project on a remote server
shows that server's runner.

## One model in two formats

A model can be on the computer as GGUF and as MLX at once. Each has a row of its own in every list, with
its size and whether it is the one in memory, and Delete in a row deletes that row's files only. The model
has one name for chats, and the runner picks the files that answer: those that came last, of the ones its
engine can run.

## How a model fits

| Badge | Meaning |
| --- | --- |
| Fits fast | It runs on the GPU with room to spare |
| Fits tight | It runs, with little memory left |
| Partly on GPU | Part of it runs outside the GPU, which is slower |
| From disk | It is read from the disk as it runs, which is slower still |
| Cluster | It needs the paired computers |
| Too large | It does not fit. **Download anyway** still gets it, and the terminal UI says why first |

The runner works this out for the computer it is on; the badge's tooltip, or the model's page in the
terminal, says why.

## Settings

Pengby reads these from its own environment:

| Variable | Meaning | Default |
| --- | --- | --- |
| `PENGBY_RUNNER_URL` | Where the runner answers | `http://127.0.0.1:11440` |
| `PENGBY_RUNNER_HOST`, `PENGBY_RUNNER_PORT` | The same in two parts, where the URL is unset | `127.0.0.1`, `11440` |
| `PENGBY_RUNNER_HOME` | The runner's folder, which holds its `token` | `~/.local/share/pengby/runner`; on Windows `%LOCALAPPDATA%\pengby\runner` |
| `PENGBY_RUNNER_BIN` | The program to start | `pengby-runner` on `PATH`, else `~/.local/bin/pengby-runner`; on Windows also in `%LOCALAPPDATA%\Pengby\bin`, or `%LOCALAPPDATA%\Haarness\bin` where an earlier install is |

## Privacy and safety

- Pengby sends the runner's token to the runner only. The server's answers leave out the token and the
  PIN of a pairing under way.
- The server's own secrets are taken out of the runner's environment when Pengby starts it.
- Starting, stopping, downloading, deleting and switching engines need a person: a request from a
  program Pengby started is refused with `403`. A published chat and a Pengby Cloud workspace have no
  runner at all.
- Usage statistics never name a local model.

Stop asks the runner through its API, whoever started it, and waits until it has saved its work, so
starting it again right away works.

When the runner does not start, the message quotes the end of what it printed. All of it is in
`pengby-runner-start.log` in Pengby's data folder.

## API

`/v1/runner/*` is listed in the [API](API.md) and offered where `/v1/info` lists `runner.v1`. The lists
answer `running: false` with a `message` while the runner is stopped, so a client can show them without
an error. A model's id goes into a path whole, its slashes as `%2F`. When a download ends, the server
reads the models again and publishes `assets.updated` with `{"resource": "provider", "action": "models"}`.
