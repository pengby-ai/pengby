# Connect Pengby Router

How Desktop, the TUI and the CLI connect a self-hosted Pengby Router as a model
provider: where the connection and its key are saved, the provider ids it gets, and
how the connection is tested. For developers and operators running their own router.

> **User guides:** [Pengby Router](https://pengby.com/docs/providers/router), [Run the router yourself](https://pengby.com/docs/cloud/self-hosted-router).

Pengby Router connects your model providers through one endpoint. A router that
Pengby Cloud runs for your account is chosen with `/router` or
`pengby account --router` instead (see [Sign in to Pengby](PENGBY-ACCOUNT.md#cloud-routers)).

## Install the router

Every Pengby release carries Pengby Router at the same version, built from the
[pengby-router](https://github.com/pengby-ai/pengby-router) repository's tag of that version:

```sh
curl -fsSL https://pengby.com/install-router.sh | sh       # macOS and Linux
```

```powershell
irm https://pengby.com/install-router.ps1 | iex             # Windows
```

These are `install.sh` and `install.ps1` with the router as their default product
(`PENGBY_PRODUCT=router` does the same with the usual installers): the SHA-256 is
checked and `pengby-router --version` must run before anything is replaced, and
`pengby-router` goes into the CLI's folder (`~/.local/bin`, or
`%LOCALAPPDATA%\Pengby\bin` on the user PATH). `PENGBY_CHANNEL`,
`PENGBY_VERSION` and `PENGBY_INSTALL_DIR` work as for the CLI. Then run
`pengby-router`; its dashboard is at `http://127.0.0.1:8080/ui`. The files are
`pengby-router-<os>-<arch>` (`.exe` on Windows) on the
[download page](https://pengby.com/download) and on the router repository's GitHub
release, with `SHA256SUMS`.

## Desktop and TUI

In Desktop, open **Settings → Providers → Connect Pengby Router**, or
**Connect a provider → Pengby Router** under **Something else**. Both appear only
while Desktop uses a server on this computer.
In the terminal, use **/providers → Connect Pengby Router**, or
**/connect → Pengby Router…**.

Enter your router address and choose **Connect**. New self-hosted routers need
no key by default. If yours requires authentication, Pengby asks for its
router access key. Wrong keys and unreachable endpoints leave your
configuration unchanged.

Use **Advanced** to give the connection a name or limit it to the current
project (**Available in**: global or project; a project connection is refused
while project configuration is turned off). You can add multiple named routers. The model picker loads
current models automatically, including the router's aliases. The address is
normalized to its `/v1` API root (`localhost:8080` becomes
`http://localhost:8080/v1`), keeping any proxy path before it.

When the TUI is attached to a remote server, the connection is checked and saved on that
server; `localhost` means the server's machine. Provider keys remain on the
router. A router access key, if required, is saved in the Pengby server's
credential store. The router connection becomes available automatically when
active work is idle.

## CLI

Run on the machine hosting the Pengby server:

```sh
pengby provider connect-router http://localhost:8080
pengby provider connect-router https://router.example --name "Team router"
pengby provider connect-router http://localhost:8080 --project   # alias: --local
```

`--name` defaults to "Pengby Router". `--project` saves the connection in this
project's configuration instead of the global one.

For a protected router, supply the key through stdin with `--key-stdin`; obtain
it from your secret manager or router owner. It is never accepted as a command
argument or written into provider configuration.

Then choose a model in the picker or use its qualified CLI name:

```sh
pengby run --model router/openai/gpt-6-astra "Hello"
pengby run --attach http://server.example:4096 \
  --model router/fast "Hello"
```

The first connection gets ID `router`; additional connections get independent
IDs such as `router_2`. Their names and endpoints can change without replacing
that identity. Use `pengby provider list` to inspect your connections.

## Router authentication

The sibling `pengby-router` repository's prepared launcher defaults to no router-key requirement:

```sh
./scripts/run-stackforward
# Opt into a generated local access key:
./scripts/run-stackforward --require-key
```

The key is prepared in the router's private `.env`. A plain router binary uses
`PENGBY_ROUTER_KEY` with `--require-key`. Existing configurations that already
list key environment variables stay protected. `--no-auth` explicitly disables
the requirement. Web UI login and upstream provider credentials are separate.

## Extension point for Cloud

Connection configuration persists an integration identity independently of the
API protocol and credentials. In `pengby.json` it reads:

```json
{
  "providers": {
    "router": {
      "integration": { "kind": "pengby-router", "deployment": "self-hosted" }
    }
  }
}
```

An installation that still keeps its providers in `config.toml` stores the same
data as `[providers.router.integration]`.

The shared connection operation owns address normalization, reachability/auth
checks and model discovery validation. Cloud can add a deployment and account
login flow that produces a compatible connection without changing conversation
model routing. Only the available self-hosted flow is shown today.

## Verification

Focused Rust connection tests cover URL normalization, no-key setup, required
keys, rejected-key recovery, independent connection IDs, dynamic models and
credential separation. Desktop Electron tests exercise the actual wizard; the
opt-in live case is enabled with `HAARNESS_ROUTER_LIVE_URL`.

The sibling router's `scripts/test-haarness-attach.py` starts temporary router
and Pengby servers, connects through the shared management operation, runs
live tools and continuation, and exercises a real tmux connection wizard plus
CLI setup. Run with `PENGBY_ROUTER_AUTH=required` for the protected-router case.
