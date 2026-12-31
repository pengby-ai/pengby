import assert from "node:assert/strict";
import test from "node:test";
import type * as T from "@haarness/sdk";
import { quickApproval } from "../src/renderer/quick-approval";
import {
  createSwarm,
  followTeam,
  markMentions,
  mentionAt,
  mentionChoices,
  shortBranch,
  tasksInOrder,
  teamCounts,
} from "../src/renderer/swarm-state";
import { describeTool, toolActivity } from "../src/renderer/transcript";

const at = "2026-01-01T10:00:00Z";
const team = (id = "one", more = {}) =>
  ({ id, title: "Auth", goal: "Split it", rootThreadId: "root", status: "active", createdAt: at, updatedAt: at, ...more }) as T.Team;
const member = (name: string, status: T.TeamMemberStatus, teamId = "one") =>
  ({ id: `m-${name}`, teamId, name, role: name, threadId: name === "coordinator" ? "root" : `chat-${name}`, status, createdAt: at }) as T.TeamMember;
const task = (id: string, status: T.TeamTaskStatus) => ({ id, teamId: "one", title: id, status, dependsOn: [] }) as unknown as T.TeamTask;
const message = (sequence: number, body = "hi") =>
  ({ id: `p${sequence}`, teamId: "one", sequence, author: "backend", body, mentions: [], createdAt: at }) as T.TeamMessage;
const snapshot = (more = {}) =>
  ({
    team: team(),
    members: [member("coordinator", "idle"), member("backend", "working"), member("ui", "waiting")],
    tasks: [task("t1", "done"), task("t2", "in_progress"), task("t3", "open")],
    messages: [message(1)],
    earlierMessages: false,
    ...more,
  }) as T.TeamSnapshot;
const event = (type: string, payload: object, threadId = "root") => ({ type, threadId, payload }) as unknown as T.EventEnvelope;

function setup(answers: Record<string, unknown>, capabilities = ["teams.v1"], selected = "") {
  const calls: [string, unknown[]][] = [];
  const swarm = createSwarm({
    connection: () => ({ id: "here", capabilities }),
    connected: () => true,
    selected: () => selected,
    call: (async (_: string, method: string, args: unknown[]) => {
      calls.push([method, args]);
      const answer = answers[method];
      if (answer instanceof Error) throw answer;
      return typeof answer === "function" ? answer(...args) : answer;
    }) as never,
  });
  return { swarm, calls };
}

test("a team follows its own events and no others", () => {
  let now = snapshot();
  now = followTeam(now, "team.member_updated", { member: member("backend", "done") });
  now = followTeam(now, "team.member_updated", { member: member("docs", "working") });
  now = followTeam(now, "team.task_updated", { task: task("t2", "done") });
  now = followTeam(now, "team.message_posted", { message: message(3) });
  now = followTeam(now, "team.message_posted", { message: message(2) });
  now = followTeam(now, "team.message_posted", { message: message(2) });
  assert.deepEqual(now.members.map((item) => [item.name, item.status]), [["coordinator", "idle"], ["backend", "done"], ["ui", "waiting"], ["docs", "working"]]);
  assert.deepEqual(now.messages.map((item) => item.sequence), [1, 2, 3]);
  assert.deepEqual(teamCounts(now), { working: 1, waiting: 1, done: 2, tasks: 3 });
  assert.equal(followTeam(now, "team.updated", { team: team("other", { title: "Other" }) }), now);
  assert.equal(followTeam(now, "team.member_updated", { member: member("x", "idle", "other") }), now);
  assert.equal(followTeam(now, "team.updated", { team: team("one", { status: "paused" }) }).team.status, "paused");
});

test("a chat's team is read once it opens, for its coordinator and its members", async () => {
  const { swarm, calls } = setup({ listTeams: [team()], getTeam: snapshot() });
  await swarm.read("here", "chat-ui");
  assert.deepEqual(calls, [["listTeams", [{ threadId: "chat-ui", limit: 1 }]], ["getTeam", ["one"]]]);
  assert.equal(swarm.of("root")?.team.title, "Auth");
  assert.equal(swarm.of("chat-ui")?.team.title, "Auth");
  assert.equal(swarm.of("elsewhere"), undefined);
  assert.equal(swarm.of(""), undefined);
});

test("nothing is asked of a server without teams, and a failed read shows nothing", async () => {
  const older = setup({}, []);
  await older.swarm.read("here", "root");
  assert.deepEqual(older.calls, []);
  const failing = setup({ listTeams: new Error("gone") });
  await failing.swarm.read("here", "root");
  assert.equal(failing.swarm.of("root"), undefined);
});

test("what happens while a team is read is not lost", async () => {
  let answer!: (value: unknown) => void;
  const { swarm } = setup({ listTeams: [team()], getTeam: () => new Promise((done) => (answer = done)) });
  const reading = swarm.read("here", "root");
  await new Promise((resolve) => setImmediate(resolve));
  swarm.event("here", event("team.member_updated", { member: member("backend", "failed") }));
  swarm.event("here", event("team.message_posted", { message: message(2, "late") }));
  answer(snapshot());
  await reading;
  assert.equal(swarm.of("root")?.members[1].status, "failed");
  assert.equal(swarm.of("root")?.messages.at(-1)?.body, "late");
});

test("a team that starts in the open chat appears, and one elsewhere waits until its chat opens", async () => {
  const { swarm, calls } = setup({ listTeams: [team()], getTeam: snapshot() }, ["teams.v1"], "root");
  swarm.event("here", event("team.updated", { team: team("far") }, "another"));
  assert.deepEqual(calls, []);
  swarm.event("here", event("team.updated", { team: team() }));
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(swarm.of("root")?.members.length, 3);
  swarm.event("here", event("team.task_updated", { task: task("t3", "review") }));
  assert.equal(swarm.of("root")?.tasks[2].status, "review");
});

test("the newest team of a chat is the one shown", async () => {
  const later = snapshot({ team: team("two", { title: "Later", createdAt: "2026-02-01T10:00:00Z" }), members: [] });
  let next: T.TeamSnapshot = snapshot();
  const { swarm } = setup({ listTeams: () => [next.team], getTeam: () => next });
  await swarm.read("here", "root");
  next = later;
  await swarm.read("here", "root");
  assert.equal(swarm.of("root")?.team.title, "Later");
});

test("a name is offered where an @ starts a word", () => {
  assert.deepEqual(mentionAt("@", 1), { start: 0, typed: "" });
  assert.deepEqual(mentionAt("ask @Ba", 7), { start: 4, typed: "ba" });
  assert.deepEqual(mentionAt("(@ui", 4), { start: 1, typed: "ui" });
  assert.equal(mentionAt("me@backend", 10), undefined);
  assert.equal(mentionAt("@backend ", 9), undefined);
  assert.deepEqual(mentionChoices(snapshot(), "ba").map((item) => item.name), ["backend"]);
  assert.equal(mentionChoices(snapshot(), "").length, 3);
});

test("mentions stand out, and code keeps its own", () => {
  const names = ["coordinator", "backend", "ui"];
  assert.equal(markMentions("@backend take `@ui` and @nobody", names), "**@backend** take `@ui` and @nobody");
  assert.equal(markMentions("Done, @coordinator.", names), "Done, **@coordinator**.");
  assert.equal(markMentions("a@ui.example", names), "a@ui.example");
  assert.equal(markMentions("```\n@ui\n```\n@ui", names), "```\n@ui\n```\n**@ui**");
  assert.equal(markMentions("**@ui** go", names), "**@ui** go");
});

test("what is left to do comes before what is done", () => {
  assert.deepEqual(tasksInOrder([task("t1", "done"), task("t2", "open"), task("t3", "done"), task("t4", "blocked")]).map((item) => item.id), ["t2", "t4", "t1", "t3"]);
  assert.equal(shortBranch("swarm/auth-1a2b/backend"), "backend");
  assert.equal(shortBranch("main"), "main");
});

test("team tools read as what they did", () => {
  assert.deepEqual(
    [describeTool("team_spawn", { name: "backend", role: "API", brief: "Do t1" }), describeTool("team_post", { body: "@ui  look\nhere" }), describeTool("team_stop", { member: "ui" }), describeTool("team_stop", {})].map((item) => [item.verb, item.target]),
    [["Added to the team", "backend"], ["Posted to the team", "@ui look here"], ["Stopped team work", "@ui"], ["Stopped team work", ""]],
  );
  assert.equal(toolActivity("team_status"), "Checking on the team");
});

test("a new member is allowed from its chat, where its brief shows whole", () => {
  const asked = { permissionId: "p", threadId: "root", permission: "team_spawn", operation: "team_spawn", detail: { name: "ui", role: "Screens", brief: "Do t1" }, patterns: ["inherit"], createdAt: at };
  assert.equal(quickApproval(asked as unknown as T.PendingPermissionInfo).whole, false);
});
