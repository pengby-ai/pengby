/**
 * Stand-ins for the external engines' own programs, so a test drives real
 * engine chats without an account, a network or a model. Each speaks the
 * protocol its engine does over stdin and stdout, and plays what the last
 * line of the message asks for:
 *
 *   approve   asks to run a command with characters in it that do not show
 *   hold      works until it is stopped, sent another message or released
 *             (the file named by MOCK_ENGINE_RELEASE appears)
 *   run: …    runs the rest of the line as a command, and holds
 *   limit     says its plan is used up
 *   role      (codex) says what it was told to be
 *   anything  answers with who it is and what it was asked
 */
import { chmodSync, existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** Writes a program at `path` that runs as `kind` ("claude", "codex", "acp"). */
export function writeEngine(path, kind) {
  writeFileSync(
    path,
    `#!${process.execPath}\nimport(${JSON.stringify(import.meta.url)}).then((engine) => engine.run(${JSON.stringify(kind)}));\n`,
  );
  chmodSync(path, 0o755);
}
/** A command whose middle reads backwards and hides a character. */
export const TRICKY = "rm -rf build/\u202egpj.sh\u202c\u200b && npm run build";
export const RESET_AT = Math.floor(Date.now() / 1000) + 3 * 3600;

const say = (message) => process.stdout.write(JSON.stringify(message) + "\n");
const lastLine = (text) => text.trim().split("\n").at(-1).trim();
const released = async () => {
  while (!existsSync(process.env.MOCK_ENGINE_RELEASE ?? "")) await new Promise((done) => setTimeout(done, 50));
};

/** An engine that is slow to start: it answers nothing while a file named after
 * its kind is in the folder MOCK_ENGINE_SLOW names. */
const started = async (kind) => {
  const folder = process.env.MOCK_ENGINE_SLOW;
  while (folder && existsSync(join(folder, kind))) await new Promise((done) => setTimeout(done, 50));
};

export async function run(kind) {
  if (process.argv.includes("--version")) {
    console.log(kind === "claude" ? "2.1.90 (Claude Code)" : "engine 1.4.2");
    return;
  }
  await started(kind);
  const engine = { claude, codex, acp }[kind]();
  createInterface({ input: process.stdin }).on("line", (line) => line.trim() && engine(JSON.parse(line)));
}

function claude() {
  const resumed = process.argv[process.argv.indexOf("--resume") + 1];
  const session = process.argv.includes("--resume") ? resumed : "mock-" + process.pid;
  let answered;
  let interrupted;
  let asked = 0;
  const reply = (text, uuids, more = {}) => {
    if (text)
      say({ type: "assistant", parent_tool_use_id: null, session_id: session, message: { id: "reply-" + uuids[0], role: "assistant", content: [{ type: "text", text }] } });
    say({
      type: "result", subtype: "success", is_error: false, result: text, stop_reason: "end_turn", num_turns: 1, session_id: session,
      total_cost_usd: 1.25, user_message_uuids: uuids,
      usage: { input_tokens: 1200, cache_read_input_tokens: 400, cache_creation_input_tokens: 0, output_tokens: 90 },
      ...more,
    });
  };
  const call = (id, name, input) =>
    say({ type: "assistant", parent_tool_use_id: null, session_id: session, message: { id: "call-" + id, role: "assistant", content: [{ type: "tool_use", id, name, input }] } });
  const returned = (id, content, failed = false) =>
    say({ type: "user", parent_tool_use_id: null, session_id: session, message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content, is_error: failed }] }, tool_use_result: { stdout: content } });
  const turn = async (message) => {
    const text = [message.message.content].flat().map((part) => part.text ?? part).join("\n");
    const uuids = [message.uuid];
    say({ type: "system", subtype: "init", session_id: session, model: "opus", apiKeySource: "none", tools: [] });
    say({ type: "user", isReplay: true, uuid: message.uuid, message: message.message, session_id: session });
    const wish = lastLine(text);
    if (/\bapprove\b/.test(wish)) {
      const id = "tool-" + ++asked;
      const input = { command: TRICKY, description: "Clean and build" };
      call(id, "Bash", input);
      const answer = await new Promise((done) => {
        answered = done;
        say({
          type: "control_request", request_id: "ask-" + asked,
          request: {
            subtype: "can_use_tool", tool_name: "Bash", input, tool_use_id: id,
            decision_reason: "This command deletes files.",
            permission_suggestions: [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: "npm run build:*" }], behavior: "allow", destination: "session" }],
          },
        });
      });
      const allowed = answer.behavior === "allow";
      returned(id, allowed ? "built" : answer.message ?? "refused", !allowed);
      return reply(`Answered ${answer.behavior}${answer.updatedPermissions?.length ? " from now on" : ""}.`, uuids);
    }
    const command = /^run: (.+)$/.exec(wish)?.[1];
    if (command || /\bhold\b/.test(wish)) {
      const id = "tool-" + ++asked;
      call(id, "Bash", command ? { command } : { command: "npm test", description: "Run the tests" });
      const how = await Promise.race([released(), new Promise((done) => (interrupted = done))]);
      returned(id, how === "stop" ? "Interrupted" : "42 passed", how === "stop");
      if (how === "stop") return reply("", uuids, { subtype: "error_during_execution", is_error: true, errors: ["stopped"] });
      return reply("The tests pass.", uuids);
    }
    if (/\blimit\b/.test(wish)) {
      say({ type: "rate_limit_event", rate_limit_info: { status: "rejected", rateLimitType: "five_hour", resetsAt: RESET_AT }, session_id: session });
      return reply("You have reached your limit.", uuids, { subtype: "error_during_execution", is_error: true });
    }
    return reply(`Claude stand-in heard: ${wish.slice(0, 80)}`, uuids);
  };
  return (message) => {
    if (message.type === "control_response") return answered?.(message.response.response);
    if (message.type === "user") return void turn(message);
    if (message.type !== "control_request") return;
    if (message.request.subtype === "interrupt") interrupted?.("stop");
    const start = message.request.subtype === "initialize" && {
      models: [
        { value: "default", displayName: "Default", description: "What your plan starts with", supportedEffortLevels: ["low", "medium", "high"] },
        { value: "opus", displayName: "Opus 5.6", description: "For hard problems", supportedEffortLevels: ["low", "medium", "high"] },
        { value: "haiku", displayName: "Haiku 5.5", description: "Quick answers" },
      ],
      account: { subscriptionType: "max", apiProvider: "firstParty" },
      current_permission_mode: "default",
    };
    say({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: start || {} } });
  };
}

function codex() {
  let turns = 0;
  let role = "";
  const answers = {
    initialize: () => ({ userAgent: "engine/1.4.2" }),
    "account/read": () => ({ account: { type: "chatgpt", planType: "pro" }, requiresOpenaiAuth: true }),
    "account/rateLimits/read": () => ({
      rateLimits: {
        limitId: "codex",
        primary: { usedPercent: 38, windowDurationMins: 300, resetsAt: RESET_AT },
        secondary: { usedPercent: 84, windowDurationMins: 10080, resetsAt: RESET_AT + 3 * 24 * 3600 },
      },
    }),
    "config/read": () => ({ config: { model: "gpt-main" }, origins: {} }),
    "model/list": () => ({
      data: [
        { id: "gpt-main", model: "gpt-main", displayName: "GPT Main", isDefault: true, supportedReasoningEfforts: [{ reasoningEffort: "medium" }, { reasoningEffort: "high" }] },
        { id: "gpt-small", model: "gpt-small", displayName: "GPT Small", supportedReasoningEfforts: [] },
      ],
    }),
  };
  return (message) => {
    if (message.id === undefined || !message.method) return;
    const start = /^thread\/(start|resume|fork)$/.test(message.method);
    if (start) role = message.params.developerInstructions ?? "";
    if (message.method === "turn/start") {
      const turn = "turn-" + ++turns;
      const threadId = message.params.threadId;
      const tell = (method, more) => say({ method, params: { threadId, turnId: turn, ...more }, emittedAtMs: 1 });
      say({ id: message.id, result: { turn: { id: turn, status: "inProgress" } } });
      tell("turn/started", { turn: { id: turn, status: "inProgress" } });
      const wish = lastLine(message.params.input.map((part) => part.text ?? "").join("\n"));
      const text = /\brole\b/.test(wish) ? `Told to be: ${role}` : `Codex stand-in heard: ${wish.slice(0, 80)}`;
      tell("item/completed", { item: { type: "agentMessage", id: "reply-" + turn, text } });
      return tell("turn/completed", { turn: { id: turn, status: "completed", error: null, items: [] } });
    }
    say({ id: message.id, result: start ? { thread: { id: "mock" }, model: "gpt-main" } : (answers[message.method]?.() ?? {}) });
  };
}

function acp() {
  const setting = (id, category, currentValue, values) => ({
    id, name: id, category, type: "select", currentValue,
    options: Object.entries(values).map(([value, name]) => ({ value, name })),
  });
  const settings = [
    setting("model", "model", "neon", { neon: "Neon", carbon: "Carbon" }),
    setting("mode", "mode", "default", { default: "Ask first", plan: "Plan" }),
  ];
  // MOCK_ENGINE_LEVELS ("low high"): the reasoning levels its models take.
  const levels = (process.env.MOCK_ENGINE_LEVELS ?? "").split(" ").filter(Boolean);
  if (levels.length) settings.push(setting("effort", "thought_level", levels[0], Object.fromEntries(levels.map((level) => [level, level]))));

  let stopped;
  let asked = 0;
  const waiting = new Map();
  const turn = async (id, sessionId, text) => {
    const update = (value) => say({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: value } });
    const settle = (stopReason) =>
      say({ jsonrpc: "2.0", id, result: { stopReason, usage: { inputTokens: 40, cachedReadTokens: 0, cachedWriteTokens: 0, outputTokens: 7, totalTokens: 47 } } });
    const wish = lastLine(text);
    let reply = `Agent stand-in heard: ${wish.slice(0, 80)}`;
    if (/\bapprove\b/.test(wish)) {
      const call = { toolCallId: "call-" + ++asked, title: "Look up a ticket", kind: "other", status: "pending", rawInput: { ticket: 7 } };
      update({ sessionUpdate: "tool_call", ...call });
      const request = "ask-" + asked;
      say({
        jsonrpc: "2.0", id: request, method: "session/request_permission",
        params: {
          sessionId, toolCall: call,
          options: [
            { optionId: "yes-1", name: "Look it up", kind: "allow_once" },
            { optionId: "yes-all", name: "Always look up tickets", kind: "allow_always" },
            { optionId: "no-1", name: "Leave it", kind: "reject_once" },
            { optionId: "no-all", name: "Never look up tickets", kind: "reject_always" },
          ],
        },
      });
      const answer = await new Promise((done) => waiting.set(request, done));
      if (answer.outcome === "cancelled") return settle("cancelled");
      update({ sessionUpdate: "tool_call_update", toolCallId: call.toolCallId, status: "completed" });
      reply = `Answered ${answer.optionId}.`;
    }
    if (/\bhold\b/.test(wish)) {
      update({ sessionUpdate: "tool_call", toolCallId: "call-hold", title: "npm test", kind: "execute", status: "in_progress", rawInput: { command: "npm test" } });
      const how = await Promise.race([released(), new Promise((done) => (stopped = done))]);
      if (how === "stop") return settle("cancelled");
      update({ sessionUpdate: "tool_call_update", toolCallId: "call-hold", status: "completed" });
      reply = "The tests pass.";
    }
    update({ sessionUpdate: "agent_message_chunk", messageId: "m" + id, content: { type: "text", text: reply } });
    settle("end_turn");
  };
  return (message) => {
    if (message.method === "session/cancel") return stopped?.("stop");
    if (!message.method) {
      waiting.get(message.id)?.(message.result.outcome);
      return void waiting.delete(message.id);
    }
    if (message.id === undefined) return;
    if (message.method === "session/prompt")
      return void turn(message.id, message.params.sessionId, message.params.prompt.map((part) => part.text ?? "").join("\n"));
    if (message.method === "session/set_config_option")
      settings.find((item) => item.id === message.params.configId).currentValue = message.params.value;
    const result = {
      initialize: {
        protocolVersion: 1,
        agentInfo: { name: "engine", version: "1.4.2" },
        agentCapabilities: { loadSession: true, promptCapabilities: { image: true }, mcpCapabilities: { http: true }, sessionCapabilities: { resume: {}, close: {}, fork: {} } },
        authMethods: [],
      },
      "session/new": { sessionId: "mock-" + process.pid, configOptions: settings },
    }[message.method] ?? { configOptions: settings };
    say({ jsonrpc: "2.0", id: message.id, result });
  };
}
