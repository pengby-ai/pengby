import type { PendingPermissionInfo } from "@haarness/sdk";

/** What an approval asks for, by its kind. */
export const permissionTitles: Record<string, string> = {
  bash: "Run a command",
  read: "Read a file",
  edit: "Edit a file",
  write: "Write a file",
  external_directory: "Access a folder outside this project",
  webfetch: "Open a web page",
  workflow: "Run a workflow",
  agent_switch: "Switch the active agent",
  media_generate: "Generate media",
  mcp_resource_list: "List an MCP server's resources",
  mcp_resource_read: "Read a resource from an MCP server",
  browser: "Use the browser",
  browser_site: "Allow site access",
  multiple: "Allow browser and file access",
  doom_loop: "Repeat this action",
  computer: "Use this Mac",
  delegate_harness: "Hand work to an external engine",
  team_spawn: "Start a team member",
};
/** The same, for what an external engine asks: a whole sentence each, since
 * the engine's name does not sit in the same place in every language. */
export const engineTitles: Record<string, string> = {
  bash: "{engine} wants to run a command",
  read: "{engine} wants to read a file",
  list: "{engine} wants to look through a folder",
  edit: "{engine} wants to edit a file",
  external_directory: "{engine} wants to use a folder outside this project",
  webfetch: "{engine} wants to open a web page",
};
export const permissionCategory = (permission: Pick<PendingPermissionInfo, "permission" | "operation">) =>
  permission.permission || permission.operation.split(":")[0];
