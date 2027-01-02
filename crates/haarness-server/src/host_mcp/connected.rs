//! The person's MCP servers and extensions, for an engine to look up.
//!
//! Their tools can run to hundreds, and an engine puts every schema it is
//! offered into each request. So it gets two tools instead: one to find what
//! it needs, and one to call that.

use std::collections::BTreeMap;

use haarness_core::{
    CoreError, CoreResult, ExternalTurnHost, ToolDefinition, ToolOutput, some_names,
};
use serde_json::{Value, json};

pub(super) const MCP_TOOLS: &str = "pengby_mcp_tools";
pub(super) const MCP_CALL: &str = "pengby_mcp_call";

/// The name the two resource tools are listed under.
const RESOURCES: &str = "resources";
/// The most bytes the servers and their tools take in the description, which
/// the engine sends its model with each request.
const SUMMARY_BYTES: usize = 2 * 1024;
/// The most characters of one server's name there.
const LABEL_CHARS: usize = 40;
/// The most bytes of definitions one look returns.
const LOOK_BYTES: usize = 24 * 1024;
/// The most bytes of names a look gives of the tools it had no room for.
const LEFT_OUT_BYTES: usize = 2 * 1024;

/// Whether an engine may call Pengby's tool `name` through [`MCP_CALL`]: one
/// of an MCP server's or an extension's, never one of Pengby's own.
pub(super) fn is_bridgeable_extension(name: &str) -> bool {
    name.starts_with("mcp__")
        || name.starts_with("ext__")
        || matches!(name, "mcp_resource_list" | "mcp_resource_read")
}

/// A tool and where it comes from.
struct Connected {
    source: String,
    /// Its name without that.
    short: String,
    tool: ToolDefinition,
}

impl Connected {
    fn of(host: &dyn ExternalTurnHost, tool: ToolDefinition) -> Option<Self> {
        if !is_bridgeable_extension(&tool.name) {
            return None;
        }
        let (source, short) = if let Some(rest) = tool.name.strip_prefix("mcp__") {
            // A server's name may hold `__` itself.
            let server = host.tool_server(&tool.name);
            match server.and_then(|server| {
                let short = rest.strip_prefix(server.as_str())?.strip_prefix("__")?;
                Some((server.clone(), short.to_owned()))
            }) {
                Some(named) => named,
                None => split(rest),
            }
        } else if let Some(rest) = tool.name.strip_prefix("ext__") {
            split(rest)
        } else {
            (RESOURCES.to_owned(), tool.name.clone())
        };
        Some(Self {
            source,
            short,
            tool,
        })
    }
}

fn split(rest: &str) -> (String, String) {
    let (source, short) = rest.split_once("__").unwrap_or((rest, rest));
    (source.to_owned(), short.to_owned())
}

/// What of `tools` an engine may look up, in the order it is listed.
fn connected(host: &dyn ExternalTurnHost, tools: Vec<ToolDefinition>) -> Vec<Connected> {
    let mut found: Vec<Connected> = tools
        .into_iter()
        .filter_map(|tool| Connected::of(host, tool))
        .collect();
    found.sort_by(|left, right| {
        let key = |one: &Connected| (one.source == RESOURCES, one.source.to_lowercase());
        key(left)
            .cmp(&key(right))
            .then_with(|| left.tool.name.cmp(&right.tool.name))
    });
    found
}

/// The two tools, when there is anything for them to reach.
pub(super) fn definitions(
    host: &dyn ExternalTurnHost,
    tools: &[ToolDefinition],
) -> Option<[ToolDefinition; 2]> {
    let connected = connected(host, tools.to_vec());
    if connected.is_empty() {
        return None;
    }
    Some([
        ToolDefinition {
            name: MCP_TOOLS.into(),
            description: format!(
                "Look up the tools of the MCP servers and extensions the person has connected to \
                 Pengby: each one's exact name, what it does and its input schema. Do this before \
                 you call one with {MCP_CALL}. Where you have the same server yourself, use your \
                 own. Available: {}.",
                summary(&connected)
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "server": {"type": "string", "description": "Only the tools of this server or extension."},
                    "query": {"type": "string", "description": "Words to look for in the names and descriptions."},
                },
                "additionalProperties": false,
            }),
        },
        ToolDefinition {
            name: MCP_CALL.into(),
            description: format!(
                "Call one tool of an MCP server or extension connected to Pengby. {MCP_TOOLS} \
                 tells its exact name and the arguments it takes."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tool": {"type": "string", "description": format!("The tool's exact name, as {MCP_TOOLS} gives it.")},
                    "arguments": {"type": "object", "description": "Its arguments, by its own input schema.", "default": {}},
                },
                "required": ["tool"],
                "additionalProperties": false,
            }),
        },
    ])
}

/// `linear (8 tools: list_issues, get_issue and 6 more), postgres (1 tool:
/// query)`, in at most [`SUMMARY_BYTES`].
fn summary(connected: &[Connected]) -> String {
    let mut groups: BTreeMap<(bool, String), Vec<&str>> = BTreeMap::new();
    for one in connected {
        let label = one.source.chars().take(LABEL_CHARS).collect();
        groups
            .entry((one.source == RESOURCES, label))
            .or_default()
            .push(&one.short);
    }
    let told = |room: usize| -> Vec<String> {
        groups
            .iter()
            .map(|((resources, label), tools)| {
                let names = some_names(tools, room);
                if *resources {
                    return format!("{label} ({names})");
                }
                let count = tools.len();
                let tools = if count == 1 { "tool" } else { "tools" };
                // Only a count again would say nothing.
                if room == 0 || names.ends_with(&format!("{count} more")) {
                    format!("{label} ({count} {tools})")
                } else {
                    format!("{label} ({count} {tools}: {names})")
                }
            })
            .collect()
    };
    let size = |told: &[String]| told.iter().map(|one| one.len() + 2).sum::<usize>();
    // Every server is named before any has more of its tools named.
    let room = (SUMMARY_BYTES / groups.len()).min(SUMMARY_BYTES / 4);
    let fitting = [room, room / 2, room / 4, 0]
        .into_iter()
        .map(told)
        .find(|told| size(told) <= SUMMARY_BYTES)
        .unwrap_or_else(|| told(0));
    let fitting: Vec<&str> = fitting.iter().map(String::as_str).collect();
    some_names(&fitting, SUMMARY_BYTES)
}

/// Answers a call of [`MCP_TOOLS`].
pub(super) fn look(host: &dyn ExternalTurnHost, arguments: &Value) -> CoreResult<ToolOutput> {
    let given = |key: &str| {
        arguments[key]
            .as_str()
            .map(|value| value.trim().to_lowercase())
            .filter(|value| !value.is_empty())
    };
    let mut found = connected(host, host.tools());
    if found.is_empty() {
        return Err(CoreError::Invalid(
            "No MCP server or extension is connected to Pengby now.".into(),
        ));
    }
    if let Some(server) = given("server") {
        let mut sources: Vec<String> = found.iter().map(|one| one.source.clone()).collect();
        sources.dedup();
        let exact = sources.iter().any(|source| source.to_lowercase() == server);
        found.retain(|one| {
            let source = one.source.to_lowercase();
            source == server || !exact && source.contains(&server)
        });
        if found.is_empty() {
            let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
            return Err(CoreError::Invalid(format!(
                "Nothing called \"{server}\" is connected. There are: {}.",
                some_names(&sources, LEFT_OUT_BYTES)
            )));
        }
    }
    if let Some(query) = given("query") {
        found = matching(found, &query);
        if found.is_empty() {
            return Ok(ToolOutput {
                text: format!(
                    "No tool matches \"{query}\". Try other words, or leave `query` out to see \
                     what there is."
                ),
                metadata: json!({"tools": 0}),
            });
        }
    }
    Ok(told(&found))
}

/// The tools that hold every word of `query`, or else those that hold the
/// most of them.
fn matching(found: Vec<Connected>, query: &str) -> Vec<Connected> {
    let words: Vec<&str> = query
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        return found;
    }
    let mut scored: Vec<(usize, Connected)> = found
        .into_iter()
        .map(|one| {
            let text = format!("{} {}", one.tool.name, one.tool.description).to_lowercase();
            let source = one.source.to_lowercase();
            let held = words
                .iter()
                .filter(|word| text.contains(**word) || source.contains(**word))
                .count();
            (held, one)
        })
        .collect();
    let most = scored.iter().map(|(held, _)| *held).max().unwrap_or(0);
    scored.retain(|(held, _)| most > 0 && *held == most);
    scored.into_iter().map(|(_, one)| one).collect()
}

/// As many of `found` as one answer holds, the first always, and the names of
/// the others.
fn told(found: &[Connected]) -> ToolOutput {
    let mut tools = Vec::new();
    let mut size = 0;
    let mut left_out = Vec::new();
    for one in found {
        let tool = json!({
            "name": one.tool.name,
            "server": one.source,
            "description": one.tool.description,
            "inputSchema": one.tool.input_schema,
        });
        let length = tool.to_string().len();
        if tools.is_empty() || left_out.is_empty() && size + length <= LOOK_BYTES {
            size += length;
            tools.push(tool);
        } else {
            left_out.push(one.tool.name.as_str());
        }
    }
    let shown = tools.len();
    let mut answer = json!({"tools": tools});
    if !left_out.is_empty() {
        answer["leftOut"] = json!(some_names(&left_out, LEFT_OUT_BYTES));
        answer["hint"] = json!(format!(
            "{} more tools match than fit here. Narrow it with `server` or `query` to see theirs.",
            left_out.len()
        ));
    }
    ToolOutput {
        text: answer.to_string(),
        metadata: json!({"tools": shown, "leftOut": left_out.len()}),
    }
}

/// The tool a call of [`MCP_CALL`] is for, with its arguments. Nothing of
/// Pengby's own is reached this way.
pub(super) fn meant(arguments: &Value) -> CoreResult<(String, Value)> {
    let tool = arguments["tool"].as_str().unwrap_or_default().trim();
    if tool.is_empty() {
        return Err(CoreError::Invalid(format!(
            "`tool` is missing. Give the exact name of a tool {MCP_TOOLS} lists."
        )));
    }
    if !is_bridgeable_extension(tool) {
        return Err(CoreError::PermissionDenied(format!(
            "{MCP_CALL} cannot call {tool}. It reaches only the tools of connected MCP servers \
             and extensions, as {MCP_TOOLS} lists them."
        )));
    }
    let given = match &arguments["arguments"] {
        Value::Null => json!({}),
        // Some models write an object as text.
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        given => given.clone(),
    };
    if !given.is_object() {
        return Err(CoreError::Invalid(format!(
            "`arguments` has to be an object with the arguments of {tool}."
        )));
    }
    Ok((tool.to_owned(), given))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chat with these tools, each with a name, a description and the
    /// server the settings have it from.
    struct Chat(Vec<(String, String, Option<String>)>);

    #[async_trait::async_trait]
    impl ExternalTurnHost for Chat {
        async fn approve(
            &self,
            _request: haarness_core::ExternalApproval,
        ) -> haarness_core::ExternalApprovalAnswer {
            haarness_core::ExternalApprovalAnswer::Stop
        }
        async fn ask(
            &self,
            _request: haarness_core::ExternalQuestions,
        ) -> Option<BTreeMap<String, Vec<String>>> {
            None
        }
        fn tools(&self) -> Vec<ToolDefinition> {
            self.0
                .iter()
                .map(|(name, description, _)| ToolDefinition {
                    name: name.clone(),
                    description: description.clone(),
                    input_schema: json!({"type": "object", "properties": {"id": {"type": "string"}}}),
                })
                .collect()
        }
        fn tool_server(&self, name: &str) -> Option<String> {
            self.0
                .iter()
                .find(|(known, ..)| known == name)
                .and_then(|(.., server)| server.clone())
        }
        async fn call_tool(
            &self,
            _made: &haarness_core::HostCall,
            _name: &str,
            _arguments: Value,
        ) -> CoreResult<ToolOutput> {
            Err(CoreError::Cancelled)
        }
    }

    fn chat(tools: &[(&str, &str)]) -> Chat {
        Chat(
            tools
                .iter()
                .map(|(name, description)| ((*name).into(), (*description).into(), None))
                .collect(),
        )
    }

    fn issues() -> Chat {
        chat(&[
            ("bash", "Runs a command in the issues folder."),
            ("mcp__linear__list_issues", "Lists the open issues."),
            ("mcp__linear__get_user", "Shows a person."),
            ("mcp__GitHub__list_issues", "Lists a repository's issues."),
            ("mcp__GitHub__merge", "Merges a pull request."),
            ("ext__notes__add", "Adds a note."),
            ("mcp_resource_list", "Lists what servers offer to read."),
        ])
    }

    fn found(host: &Chat, arguments: Value) -> (Vec<String>, Value) {
        let output = look(host, &arguments).unwrap();
        let answer: Value = serde_json::from_str(&output.text).unwrap_or(Value::Null);
        let names = answer["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        (names, answer)
    }

    #[test]
    fn a_look_gives_what_a_call_needs() {
        let (names, answer) = found(&issues(), json!({}));
        assert_eq!(
            names,
            [
                "mcp__GitHub__list_issues",
                "mcp__GitHub__merge",
                "mcp__linear__get_user",
                "mcp__linear__list_issues",
                "ext__notes__add",
                "mcp_resource_list",
            ]
        );
        assert_eq!(
            answer["tools"][3],
            json!({
                "name": "mcp__linear__list_issues",
                "server": "linear",
                "description": "Lists the open issues.",
                "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}},
            })
        );
        assert!(answer.get("leftOut").is_none() && answer.get("hint").is_none());
    }

    #[test]
    fn a_look_can_be_narrowed() {
        let names = |arguments: Value| found(&issues(), arguments).0;
        assert_eq!(
            names(json!({"server": "github"})),
            ["mcp__GitHub__list_issues", "mcp__GitHub__merge"]
        );
        assert_eq!(names(json!({"server": " NOTES "})), ["ext__notes__add"]);
        assert_eq!(names(json!({"server": "resources"})), ["mcp_resource_list"]);
        // Part of a name will do when no server is called that.
        assert_eq!(names(json!({"server": "lin"})).len(), 2);
        assert_eq!(
            names(json!({"query": "Issues list"})),
            ["mcp__GitHub__list_issues", "mcp__linear__list_issues"]
        );
        assert_eq!(
            names(json!({"query": "github issues"})),
            ["mcp__GitHub__list_issues"]
        );
        assert_eq!(
            names(json!({"server": "linear", "query": "issues"})),
            ["mcp__linear__list_issues"]
        );
        // What holds the most of the words, when nothing holds them all.
        assert_eq!(
            names(json!({"query": "merge branch"})),
            ["mcp__GitHub__merge"]
        );
        assert_eq!(names(json!({"server": "", "query": " "})).len(), 6);

        let nothing = look(&issues(), &json!({"query": "weather"})).unwrap();
        assert!(nothing.text.contains("weather"), "{}", nothing.text);
        let error = look(&issues(), &json!({"server": "jira"})).unwrap_err();
        let words = error.to_string();
        assert!(
            words.contains("jira") && words.contains("linear"),
            "{words}"
        );
        assert!(!words.contains("bash"), "{words}");
        assert!(look(&chat(&[("bash", "")]), &json!({})).is_err());
    }

    #[test]
    fn a_server_is_named_as_the_settings_name_it() {
        let mut host = chat(&[("mcp__my__docs__find", "")]);
        assert!(summary(&connected(&host, host.tools())).starts_with("my (1 tool: docs__find)"));
        host.0[0].2 = Some("my__docs".into());
        assert_eq!(
            summary(&connected(&host, host.tools())),
            "my__docs (1 tool: find)"
        );
        assert_eq!(found(&host, json!({"server": "my__docs"})).0.len(), 1);
    }

    #[test]
    fn many_servers_fit_the_description() {
        for (servers, tools) in [(1, 400), (50, 30), (300, 2)] {
            let host = Chat(
                (0..servers)
                    .flat_map(|server| {
                        (0..tools).map(move |tool| {
                            (
                                format!("mcp__server-{server:03}__a_rather_long_name_{tool:03}"),
                                "What it does.".repeat(40),
                                None,
                            )
                        })
                    })
                    .collect(),
            );
            let text = summary(&connected(&host, host.tools()));
            assert!(text.len() <= SUMMARY_BYTES, "{servers}: {}", text.len());
            if servers <= 50 {
                for server in 0..servers {
                    assert!(
                        text.contains(&format!("server-{server:03} ({tools} tools")),
                        "{text}"
                    );
                }
            } else {
                assert!(text.contains(" more"), "{text}");
            }
            let definitions = definitions(&host, &host.tools()).unwrap();
            assert!(definitions[0].description.len() < SUMMARY_BYTES + 600);

            // A look says what it had no room for, and a narrower one has it.
            let (shown, answer) = found(&host, json!({}));
            assert!(answer.to_string().len() < LOOK_BYTES + LEFT_OUT_BYTES + 600);
            let missing = servers * tools - shown.len();
            assert!(
                answer["hint"]
                    .as_str()
                    .unwrap()
                    .starts_with(&missing.to_string())
            );
            let last = format!(
                "mcp__server-{:03}__a_rather_long_name_{:03}",
                servers - 1,
                tools - 1
            );
            assert_eq!(found(&host, json!({"query": last.clone()})).0, [last]);
        }
    }

    #[test]
    fn a_long_name_and_a_huge_schema_are_given_whole() {
        let name = format!("mcp__docs__{}", "find_".repeat(20));
        let mut host = chat(&[(&name, "")]);
        host.0[0].1 = "x".repeat(LOOK_BYTES * 2);
        let (names, answer) = found(&host, json!({"server": "docs"}));
        assert_eq!(names, std::slice::from_ref(&name));
        assert_eq!(answer["tools"][0]["description"], host.0[0].1);
        assert_eq!(
            meant(&json!({"tool": format!(" {name} ")})).unwrap(),
            (name, json!({}))
        );
    }

    #[test]
    fn a_call_has_to_say_what_it_is_for() {
        assert!(meant(&json!({})).is_err());
        assert!(meant(&json!({"tool": " "})).is_err());
        let given = |arguments: Value| meant(&json!({"tool": "ext__a__b", "arguments": arguments}));
        assert_eq!(given(json!("{\"id\": 1}")).unwrap().1, json!({"id": 1}));
        assert_eq!(given(Value::Null).unwrap().1, json!({}));
        for wrong in [json!("id 1"), json!([1]), json!(1)] {
            assert!(given(wrong.clone()).is_err(), "{wrong}");
        }
    }
}
