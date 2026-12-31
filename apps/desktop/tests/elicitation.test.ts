import { test } from "node:test";
import assert from "node:assert/strict";
import { createStore } from "solid-js/store";
import type * as T from "@haarness/sdk";
import {
  checkedField,
  checkedForm,
  elicitationDraft,
  elicitationGone,
  forgetElicitation,
  keepElicitations,
  MISSING,
  pageOrigin,
  startingEntry,
  type Entry,
} from "../src/renderer/elicitation";
import { reduceEvent, type Live } from "../src/renderer/sync";

const field = (input: T.ElicitationInput, extra: Partial<T.ElicitationField> = {}): T.ElicitationField => ({
  name: "value",
  required: true,
  ...extra,
  input,
});
const options = [
  { value: "eu", label: "Europe" },
  { value: "us", label: "United States" },
  { value: "ap", label: "Asia" },
];
const problem = (input: T.ElicitationInput, entry: Entry, extra?: Partial<T.ElicitationField>) =>
  checkedField(field(input, extra), entry).problem;
const value = (input: T.ElicitationInput, entry: Entry, extra?: Partial<T.ElicitationField>) =>
  checkedField(field(input, extra), entry).value;

const asked = (id: string, threadId = "chat"): T.PendingElicitationInfo => ({
  id,
  serverName: "bookings",
  message: "Who stays?",
  threadId: threadId as T.ThreadId,
  createdAt: "2026-12-30T00:00:00Z",
  request: { mode: "form", fields: [field({ type: "text", default: "Ada" }, { name: "guest" })] },
});

test("a form starts with the server's defaults", () => {
  assert.equal(startingEntry({ type: "text", default: "Ada" }), "Ada");
  assert.equal(startingEntry({ type: "text" }), "");
  assert.equal(startingEntry({ type: "number", default: 0 }), "0");
  assert.equal(startingEntry({ type: "toggle", default: true }), true);
  assert.equal(startingEntry({ type: "choice", options, default: "us" }), 1);
  // A default the server does not offer picks nothing.
  assert.equal(startingEntry({ type: "choice", options, default: "moon" }), null);
  assert.deepEqual(startingEntry({ type: "choices", options, default: ["ap", "eu"] }), [0, 2]);
  assert.equal(startingEntry({ type: "choices", default: ["one", "two"] }), "one\ntwo");
});

test("text is held to its length in characters and to its format", () => {
  assert.equal(problem({ type: "text" }, ""), MISSING);
  assert.equal(value({ type: "text" }, " kept as written "), " kept as written ");
  assert.deepEqual(problem({ type: "text", minLength: 3 }, "ab"), {
    text: "Write at least {count} characters",
    count: 3,
  });
  // Two characters outside the basic plane are two, not four.
  assert.equal(value({ type: "text", maxLength: 2 }, "😀😀"), "😀😀");
  assert.deepEqual(problem({ type: "text", maxLength: 2 }, "abc"), {
    text: "Write no more than {count} characters",
    count: 2,
  });
  const email = { type: "text", format: "email" } as const;
  assert.equal(value(email, " ada@example.com "), "ada@example.com");
  for (const bad of ["ada", "@example.com", "ada@", "a@b@c", "a da@example.com"])
    assert.equal(problem(email, bad)?.text, "Enter a full email address", bad);
  assert.equal(problem({ type: "text", format: "uri" }, "example")?.text, "Enter a full web address");
  assert.equal(value({ type: "text", format: "uri" }, "https://example.com/a"), "https://example.com/a");
});

test("dates are real ones, and a moment is sent with its zone", () => {
  const date = { type: "text", format: "date" } as const;
  assert.equal(value(date, "2028-02-29"), "2028-02-29");
  for (const bad of ["2027-02-29", "2026-13-01", "2026-1-1", "?"])
    assert.equal(problem(date, bad)?.text, "Enter a full date", bad);
  const moment = { type: "text", format: "date-time", default: "2026-12-30T09:00:00Z" } as const;
  // Shown in this computer's zone, and the same moment when it is sent.
  assert.equal(value(moment, startingEntry(moment)), "2026-12-30T09:00:00.000Z");
  assert.ok(problem(moment, "?"));
});

test("numbers are read whole and kept within their limits", () => {
  const nights = { type: "number", integer: true, minimum: 1, maximum: 14 } as const;
  assert.equal(value(nights, " 3 "), 3);
  assert.equal(value(nights, "3.0"), 3);
  assert.equal(problem(nights, "")?.text, "Fill this in");
  assert.equal(problem(nights, "three")?.text, "This needs a number");
  assert.equal(problem(nights, "0x10")?.text, "This needs a number");
  assert.equal(problem(nights, "2.5")?.text, "Enter a whole number");
  assert.deepEqual(problem(nights, "0"), { text: "Enter {count} or more", count: 1 });
  assert.deepEqual(problem(nights, "15"), { text: "Enter {count} or less", count: 14 });
  assert.equal(value({ type: "number" }, "-1.5e2"), -150);
  assert.equal(problem({ type: "number" }, "1e999")?.text, "This needs a number");
  // Rounded on its way, it would not be the number the person wrote.
  assert.ok(problem({ type: "number", integer: true }, "12345678901234567890"));
});

test("choices are sent by their value, and only those offered", () => {
  assert.equal(value({ type: "choice", options }, 2), "ap");
  assert.equal(problem({ type: "choice", options }, null), MISSING);
  assert.equal(problem({ type: "choice", options }, 9), MISSING);
  // In the server's order, whatever the order they were ticked in.
  assert.deepEqual(value({ type: "choices", options }, [2, 0]), ["eu", "ap"]);
  assert.equal(problem({ type: "choices", options }, []), MISSING);
  assert.deepEqual(problem({ type: "choices", options, minItems: 2 }, [0]), { text: "Pick at least {count}", count: 2 });
  assert.deepEqual(problem({ type: "choices", options, maxItems: 1 }, [0, 1]), {
    text: "Pick no more than {count}",
    count: 1,
  });
  assert.deepEqual(value({ type: "choices" }, " one \n\n two"), ["one", "two"]);
});

test("a form is sent whole: optional blanks are left out and a box is always yes or no", () => {
  const fields = [
    field({ type: "text" }, { name: "guest" }),
    field({ type: "number" }, { name: "nights" }),
    field({ type: "toggle" }, { name: "breakfast" }),
    field({ type: "text" }, { name: "note", required: false }),
    field({ type: "choices", options, minItems: 2 }, { name: "regions", required: false }),
    field({ type: "text" }, { name: "__proto__" }),
  ];
  const good = checkedForm(fields, ["Ada", "2", false, "", [], "x"]);
  assert.deepEqual(good.problems, {});
  assert.deepEqual(JSON.parse(JSON.stringify(Object.entries(good.content))), [
    ["guest", "Ada"],
    ["nights", 2],
    ["breakfast", false],
    ["__proto__", "x"],
  ]);
  const bad = checkedForm(fields, ["", "two", true, "", [1], "x"]);
  assert.deepEqual(Object.keys(bad.problems), ["0", "1", "4"]);
});

test("only a web page, or one on this computer, is offered to open", () => {
  assert.equal(pageOrigin("https://auth.example.com:8443/a?b=c"), "https://auth.example.com:8443");
  assert.equal(pageOrigin("http://127.0.0.1:3000/done"), "http://127.0.0.1:3000");
  assert.equal(pageOrigin("http://localhost/done"), "http://localhost");
  for (const bad of [
    "http://example.com/",
    "http://localhost.example.com/",
    "javascript:alert(1)",
    "data:text/html,hi",
    "file:///etc/hosts",
    "https://user:word@example.com/",
    "nonsense",
  ])
    assert.equal(pageOrigin(bad), undefined, bad);
  // Letters that only look like another site's are shown as they are sent.
  assert.equal(pageOrigin("https://gіthub.com/"), "https://xn--gthub-n2e.com");
});

test("a late answer is told apart from other failures", () => {
  assert.equal(elicitationGone(new Error("not found: elicitation 12")), true);
  assert.equal(elicitationGone(new Error("not found: thread 12")), false);
});

test("what is filled in stays while the request waits, and goes with it", () => {
  const [draft, set] = elicitationDraft("home", asked("a"));
  set("entries", 0, "half writ");
  assert.equal(elicitationDraft("home", asked("a"))[0].entries[0], "half writ");
  elicitationDraft("away", asked("b"))[1]("entries", 0, "elsewhere");
  // Another project's list says nothing about this one's.
  keepElicitations("away", []);
  assert.equal(elicitationDraft("home", asked("a"))[0], draft);
  assert.equal(elicitationDraft("away", asked("b"))[0].entries[0], "Ada");
  keepElicitations("home", [{ id: "a" }]);
  assert.equal(elicitationDraft("home", asked("a"))[0].entries[0], "half writ");
  forgetElicitation("a");
  assert.equal(elicitationDraft("home", asked("a"))[0].entries[0], "Ada");
  forgetElicitation("a");
  forgetElicitation("b");
});

test("events add a request once and take it away with what was filled in", () => {
  const [state, set] = createStore<Live>({
    selected: "chat",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, { type, threadId: "chat", payload } as unknown as T.EventEnvelope);
  event("elicitation.requested", asked("a"));
  event("elicitation.requested", asked("b"));
  const first = state.elicitations[0];
  event("elicitation.requested", asked("a"));
  assert.deepEqual(state.elicitations.map((item) => item.id), ["a", "b"]);
  assert.equal(state.elicitations[0], first);
  elicitationDraft("home", state.elicitations[0]!)[1]("entries", 0, "typed");
  event("elicitation.resolved", { id: "a", threadId: "chat", action: "accept" });
  assert.deepEqual(state.elicitations.map((item) => item.id), ["b"]);
  assert.equal(elicitationDraft("home", asked("a"))[0].entries[0], "Ada");
  forgetElicitation("a");
});
