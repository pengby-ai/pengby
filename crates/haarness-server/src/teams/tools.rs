//! What a chat is told about the team tools. The runtime runs their calls,
//! and offers them only to a chat that leads a team, works for one or asks
//! for one.

use std::sync::Arc;

use async_trait::async_trait;
use haarness_core::{
    CoreError, CoreResult, MAX_TEAM_WORKERS, TEAM_CREATE_TOOL, TEAM_POST_TOOL, TEAM_SPAWN_TOOL,
    TEAM_STATUS_TOOL, TEAM_STOP_TOOL, TEAM_TASK_TOOL, Tool, ToolContext, ToolDefinition,
    ToolOutput,
};
use haarness_protocol::MAX_TEAM_MESSAGE;
use serde_json::{Value, json};

/// Every team tool, for the registry of a server whose chats can lead teams.
#[must_use]
pub fn team_tools() -> Vec<Arc<dyn Tool>> {
    [
        TEAM_CREATE_TOOL,
        TEAM_SPAWN_TOOL,
        TEAM_POST_TOOL,
        TEAM_TASK_TOOL,
        TEAM_STATUS_TOOL,
        TEAM_STOP_TOOL,
    ]
    .into_iter()
    .map(|name| Arc::new(TeamTool(name)) as Arc<dyn Tool>)
    .collect()
}

struct TeamTool(&'static str);

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn task_status() -> Value {
    json!({
        "type": "string",
        "enum": ["open", "in_progress", "review", "done", "blocked"],
        "description": "review: someone should check it. done: it is verified, not merely written. blocked: say why on the board."
    })
}

fn depends_on() -> Value {
    json!({
        "type": "array",
        "items": {"type": "string"},
        "description": "Ids of tasks that have to be done first, such as [\"t1\"]."
    })
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

#[async_trait]
impl Tool for TeamTool {
    fn definition(&self) -> ToolDefinition {
        let (description, input_schema) = match self.0 {
            TEAM_CREATE_TOOL => (
                "Make this chat the coordinator of a team of agents, with a shared task list and \
                 a message board. Only for work the person wants a team on: several substantial \
                 pieces that can go on side by side. This starts nobody; team_spawn does."
                    .to_owned(),
                object(
                    json!({
                        "title": text("A few words that name the team's work."),
                        "goal": text("What has to be true in the end, and how that is checked."),
                        "tasks": {
                            "type": "array",
                            "description": "The first tasks. They become t1, t2, … in this order, which is how depends_on names them.",
                            "items": object(
                                json!({
                                    "title": text("One outcome, on one line."),
                                    "description": text("What belongs to it, and the check that proves it."),
                                    "owner": text("The name of the member meant for it, if already clear."),
                                    "depends_on": depends_on(),
                                }),
                                &["title"],
                            ),
                        },
                    }),
                    &["title", "goal"],
                ),
            ),
            TEAM_SPAWN_TOOL => (
                format!(
                    "Start a member of your team in a chat of its own. It begins with the brief \
                     at once and works while you go on; its report on the board wakes you. It \
                     sees nothing of this chat, so the brief has to hold everything: the task ids, \
                     the files that are its own, what it must leave alone, and the check that \
                     proves the work. At most {MAX_TEAM_WORKERS} members. A member that has \
                     finished keeps its chat: give it more work with team_post instead of \
                     starting another."
                ),
                object(
                    json!({
                        "name": text("What @ calls it: short, lowercase, for what it does, such as backend, ui or review."),
                        "role": text("Its part in a few words. The person reads this."),
                        "brief": text("The whole assignment, in Markdown."),
                        "agent": text("An agent to run it, by id. Your own when left out."),
                        "model": text("A model, as provider/model or a bare id. Your own when left out."),
                        "workspace": {
                            "type": "string",
                            "enum": ["inherit", "worktree"],
                            "description": "worktree: a Git worktree and branch of its own, for members who change files. inherit (the default): your folder, for reading, reviewing and testing."
                        },
                    }),
                    &["name", "role", "brief"],
                ),
            ),
            TEAM_POST_TOOL => (
                "Write on the team's board. Everyone in the team and the person can read it. Each \
                 @name in it wakes that member with everything it has not read, which costs a \
                 turn: name only who has something to do. Report results with @coordinator."
                    .to_owned(),
                object(
                    json!({
                        "body": {
                            "type": "string",
                            "maxLength": MAX_TEAM_MESSAGE,
                            "description": "The message, in Markdown. A name in code (`@name`) wakes nobody."
                        },
                    }),
                    &["body"],
                ),
            ),
            TEAM_TASK_TOOL => (
                "Add a task to the team's list, or change one. With an id it changes only the \
                 fields given: take a task with owner \"me\" and status in_progress before you \
                 start on it. Without an id it adds a task, which needs a title."
                    .to_owned(),
                object(
                    json!({
                        "id": text("The task to change, such as t2. Leave out to add one."),
                        "title": text("One outcome, on one line."),
                        "description": text("What belongs to it, and the check that proves it."),
                        "owner": text("A member's name, \"me\", or \"none\" to free it."),
                        "status": task_status(),
                        "depends_on": depends_on(),
                    }),
                    &[],
                ),
            ),
            TEAM_STATUS_TOOL => (
                "The team at a glance: each member with its status and branch, the tasks, and the \
                 board messages you have not read. Not for waiting: a message that names you \
                 wakes you by itself."
                    .to_owned(),
                object(json!({}), &[]),
            ),
            _ => (
                "Stop one member, or close the whole team. Running turns end where they are. \
                 Worktrees and branches stay unless clean_worktrees is set, and even then every \
                 one with uncommitted changes or unmerged commits is kept."
                    .to_owned(),
                object(
                    json!({
                        "member": text("Whom to stop. Leave out to close the team."),
                        "outcome": {
                            "type": "string",
                            "enum": ["completed", "stopped"],
                            "description": "When closing the team: completed once the goal is met and verified, else stopped (the default)."
                        },
                        "clean_worktrees": {
                            "type": "boolean",
                            "description": "Also remove the worktrees whose work is committed and merged."
                        },
                    }),
                    &[],
                ),
            ),
        };
        ToolDefinition {
            name: self.0.into(),
            description,
            input_schema,
        }
    }

    fn side_effectful(&self) -> bool {
        self.0 != TEAM_STATUS_TOOL
    }

    /// They change the team, never the files of the chat that calls: nothing
    /// there has to be kept for undo.
    fn side_effectful_for(&self, _arguments: &Value) -> bool {
        false
    }

    async fn execute(&self, _arguments: Value, _context: ToolContext) -> CoreResult<ToolOutput> {
        Err(CoreError::Invalid(format!(
            "{} works only in a chat.",
            self.0
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runtime_knows_every_tool_and_a_model_sees_which_fields_it_needs() {
        let tools = team_tools();
        assert_eq!(tools.len(), 6);
        for tool in tools {
            let definition = tool.definition();
            assert!(haarness_core::is_team_tool(&definition.name));
            assert!(definition.description.len() > 80, "{}", definition.name);
        }
        let spawn = TeamTool(TEAM_SPAWN_TOOL);
        assert!(spawn.validate_arguments(&json!({"name": "ui"})).is_err());
        assert!(
            spawn
                .validate_arguments(&json!({"name": "ui", "role": "Screens", "brief": "Do t1."}))
                .is_ok()
        );
        let task = TeamTool(TEAM_TASK_TOOL);
        assert!(
            task.validate_arguments(&json!({"id": "t1", "status": "finished"}))
                .is_err()
        );
    }
}
