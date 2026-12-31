/** What a rule can be about, in the order people think of it; `fallback` is what Pengby does without one. */
export const permissionTools = [
  { id: "bash", title: "Run commands", detail: "Shell commands, by how they start", example: "git push *", fallback: "allow" },
  { id: "edit", title: "Change files", detail: "Writing, editing and deleting files in the project", example: "docs/**", fallback: "allow" },
  { id: "read", title: "View files", detail: "Files with a secret's name, such as .env, ask unless a rule names them", example: "*.pem", fallback: "allow" },
  { id: "external_directory", title: "Folders outside the project", detail: "Anything that reaches beyond the project's folder", example: "~/Downloads/*", fallback: "ask" },
  { id: "webfetch", title: "Open web pages", detail: "Reading a page by its address", example: "https://example.com/*", fallback: "allow" },
  { id: "websearch", title: "Web searches", detail: "Sending a query to the search provider", example: "*", fallback: "allow" },
  { id: "task", title: "Start subagents", detail: "Handing part of the work to another agent, by its name", example: "review", fallback: "allow" },
  { id: "skill", title: "Load skills", detail: "By the skill's name", example: "deploy-*", fallback: "allow" },
  { id: "media_generate", title: "Make images and video", detail: "Costs money with the provider that makes them", example: "image:*", fallback: "ask" },
  { id: "*", title: "Everything else", detail: "Also tools of MCP servers and extensions; the rules above and below come first", example: "", fallback: "allow" },
] as const;
