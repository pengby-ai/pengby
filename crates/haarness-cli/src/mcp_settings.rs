//! The settings `pengby mcp add` and `pengby mcp edit` take, and how they
//! change an MCP server that is already set up: what the command does not
//! name stays as it was.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use haarness_protocol::McpConfigureRequest;
use serde_json::Value;

use crate::jsonconfig::{MCP_IDLE_TIMEOUT, MCP_KEEP_ALIVE, McpWait, opencode_mcp};

/// One MCP server's settings as command options.
#[derive(Debug, Default, Clone, clap::Args)]
pub(super) struct McpSettings {
    /// Program that runs a local (stdio) server.
    #[arg(long)]
    pub command: Option<String>,
    /// Argument for --command (repeatable). Together they replace the
    /// arguments the server had.
    #[arg(long = "arg", allow_hyphen_values = true)]
    pub args: Vec<String>,
    /// Environment variable for --command as KEY=VALUE (repeatable). Others
    /// the server has stay.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Folder a local server runs in. An empty value takes it away.
    #[arg(long, value_name = "FOLDER")]
    pub cwd: Option<String>,
    /// URL of a remote (Streamable HTTP) server.
    #[arg(long)]
    pub url: Option<String>,
    /// Request header for --url as KEY=VALUE (repeatable). Others the server
    /// has stay.
    #[arg(long = "header", value_name = "KEY=VALUE")]
    pub headers: Vec<String>,
    /// Shell command that prints a remote server's request headers as JSON.
    /// An empty value takes it away.
    #[arg(long, value_name = "COMMAND")]
    pub headers_helper: Option<String>,
    /// Force generic MCP OAuth discovery for this remote server.
    #[arg(long, conflicts_with = "no_oauth")]
    pub oauth: bool,
    /// Disable generic OAuth auto-detection for this remote server.
    #[arg(long, conflicts_with = "oauth")]
    pub no_oauth: bool,
    /// Pre-registered public OAuth client id (otherwise use discovery/DCR).
    /// An empty value takes it away.
    #[arg(long)]
    pub oauth_client_id: Option<String>,
    /// OAuth scope to request. Repeat for multiple scopes, which replace the
    /// ones the server had.
    #[arg(long = "oauth-scope")]
    pub oauth_scopes: Vec<String>,
    /// How long the server may take to start or connect, in milliseconds.
    /// 0 goes back to the usual limit.
    #[arg(long, value_name = "MS")]
    pub startup_timeout_ms: Option<u64>,
    /// How long one tool call may run, in milliseconds. 0 goes back to the
    /// usual two minutes.
    #[arg(long, value_name = "MS")]
    pub execution_timeout_ms: Option<u64>,
    /// General limit for the server's other requests, and for its start when
    /// --startup-timeout-ms is not set. 0 goes back to the usual one.
    #[arg(long, value_name = "MS")]
    pub timeout_ms: Option<u64>,
    /// Whether a local server starts with Pengby and stays running. `false`
    /// starts it on first use and stops it once it goes unused.
    #[arg(long, value_name = "true|false", num_args = 0..=1, default_missing_value = "true")]
    pub keep_alive: Option<bool>,
    /// How many seconds a local server may go unused before it is stopped.
    /// 0 never stops it.
    #[arg(long, value_name = "SECONDS")]
    pub idle_timeout_secs: Option<u64>,
}

/// What `pengby mcp edit` can take away, besides the settings an empty value
/// clears.
#[derive(Debug, Default, Clone, clap::Args)]
pub(super) struct McpRemovals {
    /// Run the program without arguments.
    #[arg(long, conflicts_with = "args")]
    pub no_args: bool,
    /// Take an environment variable away (repeatable).
    #[arg(long, value_name = "KEY")]
    pub unset_env: Vec<String>,
    /// Take a request header away (repeatable).
    #[arg(long, value_name = "KEY")]
    pub unset_header: Vec<String>,
}

impl McpSettings {
    fn has_local(&self) -> bool {
        !self.args.is_empty() || !self.env.is_empty() || self.has_lifetime()
    }

    fn has_lifetime(&self) -> bool {
        self.keep_alive.is_some() || self.idle_timeout_secs.is_some()
    }

    fn has_remote(&self) -> bool {
        !self.headers.is_empty()
            || self.headers_helper.is_some()
            || self.oauth
            || self.no_oauth
            || self.oauth_client_id.is_some()
            || !self.oauth_scopes.is_empty()
    }

    fn is_empty(&self) -> bool {
        self.command.is_none()
            && self.url.is_none()
            && self.cwd.is_none()
            && !self.has_local()
            && !self.has_remote()
            && [
                self.timeout_ms,
                self.startup_timeout_ms,
                self.execution_timeout_ms,
            ]
            .iter()
            .all(Option::is_none)
    }

    /// A new server with these settings.
    pub(super) fn create(&self) -> Result<McpConfigureRequest> {
        anyhow::ensure!(
            self.command.is_some() != self.url.is_some(),
            "provide exactly one of --command or --url"
        );
        self.over(blank(self.url.is_some()))
    }

    /// `current` with these settings over it, for `pengby mcp add` of a
    /// server that is set up already. A different program does not get the
    /// arguments the old one had.
    pub(super) fn update(&self, current: &McpConfigureRequest) -> Result<McpConfigureRequest> {
        let mut current = current.clone();
        let program = |command: &Option<String>| {
            command
                .as_deref()
                .and_then(|command| Path::new(command.trim()).file_stem())
                .map(std::ffi::OsStr::to_owned)
        };
        if self.command.is_some()
            && self.args.is_empty()
            && program(&self.command) != program(&current.command)
        {
            current.args.clear();
        }
        self.over(current)
    }

    /// `current` with these settings and `removals` over it, for `pengby mcp
    /// edit`.
    pub(super) fn edit(
        &self,
        removals: &McpRemovals,
        current: &McpConfigureRequest,
    ) -> Result<McpConfigureRequest> {
        anyhow::ensure!(
            !self.is_empty()
                || removals.no_args
                || !removals.unset_env.is_empty()
                || !removals.unset_header.is_empty(),
            "name at least one setting to change, such as --startup-timeout-ms 60000"
        );
        let mut current = current.clone();
        if removals.no_args {
            current.args.clear();
        }
        for (names, values, kind) in [
            (
                &removals.unset_env,
                &mut current.env,
                "environment variable",
            ),
            (&removals.unset_header, &mut current.headers, "header"),
        ] {
            for name in names {
                anyhow::ensure!(
                    values.remove(name).is_some(),
                    "the server has no {kind} '{name}'"
                );
            }
        }
        self.over(current)
    }

    fn over(&self, mut entry: McpConfigureRequest) -> Result<McpConfigureRequest> {
        anyhow::ensure!(
            self.command.is_none() || self.url.is_none(),
            "provide exactly one of --command or --url"
        );
        let remote = self.url.is_some() || self.command.is_none() && entry.url.is_some();
        if remote != entry.url.is_some() {
            // From a program to an address or back: what only the old kind
            // has goes, and what both kinds have stays.
            entry = McpConfigureRequest {
                timeout_ms: entry.timeout_ms,
                startup_timeout_ms: entry.startup_timeout_ms,
                execution_timeout_ms: entry.execution_timeout_ms,
                enabled: entry.enabled,
                apps: entry.apps,
                ..blank(remote)
            };
        }
        if remote {
            anyhow::ensure!(
                !self.has_local(),
                "--arg, --env, --keep-alive and --idle-timeout-secs are only valid with --command"
            );
        } else {
            anyhow::ensure!(
                !self.has_remote(),
                "remote headers and OAuth options are only valid with --url"
            );
        }
        for (given, setting) in [
            (&self.command, &mut entry.command),
            (&self.url, &mut entry.url),
        ] {
            if let Some(given) = given {
                anyhow::ensure!(
                    !given.trim().is_empty(),
                    "--command and --url cannot be empty"
                );
                *setting = Some(given.clone());
            }
        }
        if !self.args.is_empty() {
            entry.args.clone_from(&self.args);
        }
        entry.env.extend(super::parse_mcp_key_values(
            &self.env,
            "environment variable",
        )?);
        entry
            .headers
            .extend(super::parse_mcp_key_values(&self.headers, "header")?);
        for (given, setting) in [
            (&self.cwd, &mut entry.cwd),
            (&self.headers_helper, &mut entry.headers_helper),
            (&self.oauth_client_id, &mut entry.oauth_client_id),
        ] {
            if let Some(given) = given {
                *setting = Some(given.clone()).filter(|given| !given.trim().is_empty());
            }
        }
        if self.oauth || self.no_oauth {
            entry.oauth = Some(self.oauth);
        }
        if !self.oauth_scopes.is_empty() {
            entry.oauth_scopes.clone_from(&self.oauth_scopes);
        }
        for (given, setting) in [
            (self.timeout_ms, &mut entry.timeout_ms),
            (self.startup_timeout_ms, &mut entry.startup_timeout_ms),
            (self.execution_timeout_ms, &mut entry.execution_timeout_ms),
        ] {
            if given.is_some() {
                *setting = given;
            }
        }
        if self.keep_alive.is_some() {
            entry.keep_alive = self.keep_alive;
        }
        if self.idle_timeout_secs.is_some() {
            entry.idle_timeout_secs = self.idle_timeout_secs;
        }
        Ok(entry.normalized())
    }
}

/// A server of either kind with nothing set.
pub(super) fn blank(remote: bool) -> McpConfigureRequest {
    McpConfigureRequest {
        transport: if remote { "streamable_http" } else { "stdio" }.into(),
        command: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        headers_helper: None,
        timeout_ms: None,
        startup_timeout_ms: None,
        execution_timeout_ms: None,
        oauth: None,
        oauth_client_id: None,
        oauth_scopes: Vec::new(),
        enabled: true,
        apps: None,
        owner: None,
        keep_alive: None,
        lazy: None,
        idle_timeout_secs: None,
    }
}

/// The keys to write (`None` removes one) into the entry `raw`, as written,
/// for the waits an edit from `before` to `after` changed. The key the entry
/// has stays the one it has when its unit can say the new wait; the other
/// spellings of the same wait go, since only one is read.
pub(super) fn wait_changes(
    raw: &Value,
    before: &McpConfigureRequest,
    after: &McpConfigureRequest,
) -> Vec<(String, Option<Value>)> {
    let mut fields = Vec::new();
    for wait in McpWait::ALL {
        let old = *wait.of(&mut before.clone());
        let new = *wait.of(&mut after.clone());
        if old == new {
            continue;
        }
        let unit = McpWait::plain_unit(raw);
        let written = wait
            .plain_keys()
            .iter()
            .map(|key| (*key, unit))
            .chain(wait.millis_keys().iter().map(|key| (*key, 1)))
            .filter(|(key, _)| raw.get(*key).is_some())
            .collect::<Vec<_>>();
        let target = new.map(|new| {
            let (key, unit) = written
                .iter()
                .copied()
                .find(|(_, unit)| new.is_multiple_of(*unit))
                .unwrap_or_else(|| {
                    // opencode has a `timeout` of its own, in milliseconds.
                    if wait == McpWait::General && opencode_mcp(raw) {
                        ("timeout", 1)
                    } else {
                        (wait.millis_keys()[0], 1)
                    }
                });
            (key, new / unit)
        });
        fields.extend(
            written
                .iter()
                .filter(|(key, _)| target.is_none_or(|(kept, _)| kept != *key))
                .map(|(key, _)| ((*key).to_owned(), None)),
        );
        if let Some((key, value)) = target {
            fields.push((key.to_owned(), Some(Value::from(value))));
        }
    }
    fields
}

/// The keys to write (`None` removes one) for the settings an edit changed
/// that say when a local server runs, each under the spelling `raw` has.
/// `lazy` goes with an edit of `keepAlive`, which would win over it.
pub(super) fn lifetime_changes(
    raw: &Value,
    before: &McpConfigureRequest,
    after: &McpConfigureRequest,
) -> Vec<(String, Option<Value>)> {
    let written = |keys: [&'static str; 2]| {
        keys.into_iter()
            .find(|key| raw.get(*key).is_some())
            .unwrap_or(keys[0])
            .to_owned()
    };
    let mut fields = Vec::new();
    if before.keep_alive != after.keep_alive {
        fields.push((written(MCP_KEEP_ALIVE), after.keep_alive.map(Value::Bool)));
    }
    if before.lazy != after.lazy {
        fields.push(("lazy".to_owned(), after.lazy.map(Value::Bool)));
    }
    if before.idle_timeout_secs != after.idle_timeout_secs {
        fields.push((
            written(MCP_IDLE_TIMEOUT),
            after.idle_timeout_secs.map(Value::from),
        ));
    }
    fields
}

/// An edit that makes a program an address or an address a program.
pub(super) struct KindChange {
    /// The keys to write (`None` removes one) for the change of kind alone.
    pub fields: Vec<(String, Option<Value>)>,
    /// The entry once those are written, as in its file and as read, for the
    /// rest of the edit to start from.
    pub raw: Value,
    pub before: McpConfigureRequest,
}

/// The change of kind in an edit from `before`, written as `raw`, to `after`:
/// the names that say which of the two a server is change, and the settings
/// only the old kind has go, so another reading of the file does not take
/// them up. `None` when the kind stays.
pub(super) fn kind_change(
    raw: &Value,
    before: &McpConfigureRequest,
    after: &McpConfigureRequest,
) -> Option<KindChange> {
    let is_remote = |entry: &McpConfigureRequest| entry.transport != "stdio";
    let remote = is_remote(after);
    if is_remote(before) == remote {
        return None;
    }
    let mut fields = Vec::new();
    if raw.get("type").is_some() {
        let kind = match (opencode_mcp(raw), remote) {
            (true, true) => "remote",
            (true, false) => "local",
            (false, true) => "http",
            (false, false) => "stdio",
        };
        fields.push(("type".to_owned(), Some(Value::from(kind))));
    }
    if raw.get("transport").is_some() {
        let transport = Value::from(after.transport.as_str());
        fields.push(("transport".to_owned(), Some(transport)));
    }
    let gone: &[&str] = if remote {
        &[
            "command",
            "args",
            "env",
            "environment",
            "keepAlive",
            "keep_alive",
            "lazy",
            "idleTimeoutSecs",
            "idle_timeout_secs",
        ]
    } else {
        &[
            "url",
            "headers",
            "headersHelper",
            "oauth",
            "oauthClientId",
            "oauthScopes",
            "auth",
        ]
    };
    fields.extend(
        gone.iter()
            .filter(|key| raw.get(**key).is_some())
            .map(|key| ((*key).to_owned(), None)),
    );
    let mut raw = raw.clone();
    if let Some(entry) = raw.as_object_mut() {
        for (key, value) in &fields {
            match value {
                Some(value) => entry.insert(key.clone(), value.clone()),
                None => entry.remove(key),
            };
        }
    }
    Some(KindChange {
        fields,
        raw,
        before: McpConfigureRequest {
            cwd: before.cwd.clone(),
            timeout_ms: before.timeout_ms,
            startup_timeout_ms: before.startup_timeout_ms,
            execution_timeout_ms: before.execution_timeout_ms,
            enabled: before.enabled,
            apps: before.apps,
            ..blank(remote)
        },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jsonconfig::mcp_entry;

    fn settings(args: &[&str]) -> (McpSettings, McpRemovals) {
        #[derive(clap::Parser)]
        struct Options {
            #[command(flatten)]
            settings: McpSettings,
            #[command(flatten)]
            removals: McpRemovals,
        }
        let options =
            <Options as clap::Parser>::try_parse_from(std::iter::once(&"mcp").chain(args)).unwrap();
        (options.settings, options.removals)
    }

    /// `raw` after the edit, as its file would hold it.
    fn edited(raw: &Value, args: &[&str]) -> Result<Value> {
        let before = mcp_entry(raw).unwrap();
        let (settings, removals) = settings(args);
        let after = settings.edit(&removals, &before)?;
        Ok(written(raw, &before, &after))
    }

    fn written(raw: &Value, before: &McpConfigureRequest, after: &McpConfigureRequest) -> Value {
        let mut raw = raw.clone();
        for (key, value) in crate::mcp_changes(&raw.clone(), before, after) {
            let entry = raw.as_object_mut().unwrap();
            match value {
                Some(value) => entry.insert(key, value),
                None => entry.remove(&key),
            };
        }
        // What is written reads back as the edit asked.
        assert_eq!(
            serde_json::to_value(mcp_entry(&raw).unwrap()).unwrap(),
            serde_json::to_value(after).unwrap()
        );
        raw
    }

    #[test]
    fn an_edit_changes_only_the_settings_it_names() {
        let raw = json!({"command": "npx", "args": ["-y", "files"], "cwd": "tools", "timeout": 90,
            "env": {"A": "1", "B": "2"}, "apps": false, "x-note": "keep"});
        assert_eq!(
            edited(
                &raw,
                &[
                    "--env",
                    "B=3",
                    "--unset-env",
                    "A",
                    "--execution-timeout-ms",
                    "600000"
                ]
            )
            .unwrap(),
            json!({"command": "npx", "args": ["-y", "files"], "cwd": "tools", "timeout": 90,
                "env": {"B": "3"}, "apps": false, "x-note": "keep", "executionTimeoutMs": 600_000})
        );
        // Another program keeps the arguments in an edit, unless told not to.
        assert_eq!(
            edited(&raw, &["--command", "bunx"]).unwrap()["args"],
            json!(["-y", "files"])
        );
        assert_eq!(
            edited(&raw, &["--command", "files", "--no-args", "--cwd", ""]).unwrap(),
            json!({"command": "files", "args": [], "timeout": 90, "env": {"A": "1", "B": "2"},
                "apps": false, "x-note": "keep"})
        );
        let remote = json!({"type": "http", "url": "https://example.test/mcp",
            "headersHelper": "mint", "headers": {"X-Tenant": "a"},
            "auth": {"clientId": "c", "scopes": ["read"]}});
        assert_eq!(
            edited(
                &remote,
                &[
                    "--header",
                    "X-Region=eu",
                    "--oauth-client-id",
                    " ",
                    "--oauth-scope",
                    ""
                ]
            )
            .unwrap(),
            json!({"type": "http", "url": "https://example.test/mcp", "headersHelper": "mint",
                "headers": {"X-Tenant": "a", "X-Region": "eu"}, "auth": {}})
        );
    }

    #[test]
    fn a_wait_is_written_in_the_key_and_unit_the_entry_has() {
        let raw = |wait: Value| {
            let mut raw = json!({"command": "server"});
            raw.as_object_mut()
                .unwrap()
                .extend(wait.as_object().unwrap().clone());
            raw
        };
        for (wait, args, expected) in [
            (
                json!({"timeout": 90}),
                ["--timeout-ms", "120000"],
                json!({"timeout": 120}),
            ),
            // Seconds cannot say it, and a `timeout` left behind would win.
            (
                json!({"timeout": 90}),
                ["--timeout-ms", "1500"],
                json!({"timeoutMs": 1500}),
            ),
            (
                json!({"startup_timeout": 45}),
                ["--startup-timeout-ms", "60000"],
                json!({"startup_timeout": 60}),
            ),
            (
                json!({"timeout": 90, "timeoutMs": 5}),
                ["--timeout-ms", "0"],
                json!({}),
            ),
        ] {
            assert_eq!(edited(&raw(wait), &args).unwrap(), raw(expected));
        }
        let opencode = json!({"type": "local", "command": ["server"]});
        assert_eq!(
            edited(&opencode, &["--timeout-ms", "1500"]).unwrap(),
            json!({"type": "local", "command": ["server"], "timeout": 1500})
        );
    }

    /// `add` of a server that is there already changes it; its arguments
    /// belong to its program and go with it.
    #[test]
    fn adding_a_known_server_keeps_what_the_command_leaves_out() {
        let raw = json!({"command": "/old/bin/files", "args": ["--root", "."], "cwd": "tools",
            "env": {"A": "1"}, "startupTimeoutMs": 45_000, "enabled": false, "x-note": "keep"});
        let before = mcp_entry(&raw).unwrap();
        let add = |args: &[&str]| {
            let after = settings(args).0.update(&before).unwrap();
            written(&raw, &before, &after)
        };
        let moved = add(&["--command", "/new/bin/files", "--env", "B=2"]);
        assert_eq!(
            moved,
            json!({"command": "/new/bin/files", "args": ["--root", "."], "cwd": "tools",
                "env": {"A": "1", "B": "2"}, "startupTimeoutMs": 45_000, "enabled": false,
                "x-note": "keep"})
        );
        assert_eq!(add(&["--command", "other"])["args"], json!([]));
        // From a program to an address: what only a program has goes.
        assert_eq!(
            add(&["--url", "https://example.test/mcp", "--no-oauth"]),
            json!({"url": "https://example.test/mcp", "startupTimeoutMs": 45_000,
                "enabled": false, "x-note": "keep", "oauth": false})
        );
    }

    #[test]
    fn when_a_local_server_runs_is_written_in_the_entrys_own_spelling() {
        let raw = json!({"command": "server"});
        assert_eq!(
            edited(&raw, &["--keep-alive"]).unwrap(),
            json!({"command": "server", "keepAlive": true})
        );
        assert_eq!(
            edited(
                &raw,
                &["--keep-alive", "false", "--idle-timeout-secs", "60"]
            )
            .unwrap(),
            json!({"command": "server", "keepAlive": false, "idleTimeoutSecs": 60})
        );
        let snake = json!({"command": "server", "keep_alive": true, "idle_timeout_secs": 5});
        assert_eq!(
            edited(
                &snake,
                &["--keep-alive", "false", "--idle-timeout-secs", "0"]
            )
            .unwrap(),
            json!({"command": "server", "keep_alive": false, "idle_timeout_secs": 0})
        );
        // An edit of something else leaves both as they are.
        assert_eq!(
            edited(&snake, &["--env", "A=1"]).unwrap(),
            json!({"command": "server", "keep_alive": true, "idle_timeout_secs": 5,
                "env": {"A": "1"}})
        );
        let remote = json!({"type": "http", "url": "https://example.test/mcp"});
        assert!(edited(&remote, &["--keep-alive"]).is_err());
    }

    #[test]
    fn settings_that_do_not_go_together_are_refused() {
        let local = json!({"command": "server"});
        for (args, reason) in [
            (&[][..], "at least one setting"),
            (&["--header", "A=b"][..], "only valid with --url"),
            (&["--oauth-client-id", "c"][..], "only valid with --url"),
            (
                &["--url", "https://example.test/mcp", "--arg", "x"][..],
                "only valid with --command",
            ),
            (
                &["--url", "https://example.test/mcp", "--command", "x"][..],
                "exactly one",
            ),
            (&["--command", " "][..], "cannot be empty"),
            (&["--unset-env", "NONE"][..], "'NONE'"),
        ] {
            let error = edited(&local, args).unwrap_err().to_string();
            assert!(error.contains(reason), "{args:?}: {error}");
        }
        assert!(settings(&["--env", "A=b"]).0.create().is_err());
        let created = settings(&[
            "--url",
            "https://example.test/mcp",
            "--oauth-client-id",
            "",
            "--oauth-scope",
            " ",
        ])
        .0
        .create()
        .unwrap();
        assert_eq!(created.oauth_client_id, None);
        assert!(created.oauth_scopes.is_empty());
    }

    /// An `opencode.json` entry that becomes remote is one opencode reads.
    #[test]
    fn a_change_of_kind_keeps_the_entrys_own_shape() {
        let raw = json!({"type": "local", "command": ["server", "--x"], "environment": {"A": "1"},
            "timeout": 5000});
        assert_eq!(
            edited(&raw, &["--url", "https://example.test/mcp"]).unwrap(),
            json!({"type": "remote", "url": "https://example.test/mcp", "timeout": 5000})
        );
        let raw = json!({"transport": "streamable_http", "url": "https://example.test/mcp",
            "headers": {"A": "b"}, "oauthClientId": "c", "oauthScopes": ["read"]});
        assert_eq!(
            edited(&raw, &["--command", "server", "--arg", "x"]).unwrap(),
            json!({"transport": "stdio", "command": "server", "args": ["x"]})
        );
    }
}
