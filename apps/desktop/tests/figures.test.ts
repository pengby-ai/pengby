import test from "node:test";
import assert from "node:assert/strict";
import mermaid from "mermaid";
import { chartHasControls, figureLanguage, figureName, readChart, repairDiagram } from "../src/renderer/figures";

mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });
const draws = async (source: string) => {
  try {
    return (await mermaid.render("test", source)).svg;
  } catch {
    return undefined;
  }
};
/** What the reader gets: the source as written, or the first repair that draws. */
const repaired = async (source: string) => {
  for (const text of repairDiagram(source)) if (await draws(text)) return text;
  return undefined;
};

test("a fence names a diagram or a chart, open or closed", () => {
  assert.deepEqual(figureLanguage("mermaid"), { kind: "diagram", name: "mermaid", writing: false });
  assert.deepEqual(figureLanguage("Mermaid-writing"), { kind: "diagram", name: "mermaid", writing: true });
  assert.deepEqual(figureLanguage("vegalite"), { kind: "chart", name: "vega-lite", writing: false });
  assert.deepEqual(figureLanguage("vega-lite"), { kind: "chart", name: "vega-lite", writing: false });
  for (const other of [undefined, "", "ts", "mermaidx", "json"]) assert.equal(figureLanguage(other), undefined);
});

// Each of these is refused by the renderer as written (checked here too, so a
// later release that learns to read one shows it) and draws once repaired.
const slips: Record<string, string> = {
  "brackets in a label": "flowchart LR\n A[Call foo(bar)] --> B",
  "brackets in a rounded label": "flowchart LR\n A(Call foo(bar)) --> B",
  "brackets in a decision": "flowchart LR\n A{Is x > 0 (ok)?} -->|yes (y)| B",
  "brackets in a link's label": "flowchart LR\n A -->|yes (y)| B",
  "quotes inside a label": 'flowchart LR\n A[Say "hi" now] --> B',
  "a node named end": "flowchart LR\n A --> end",
  "an unclosed group": "flowchart LR\n subgraph one\n A --> B",
  "brackets in a group's title": "flowchart LR\n subgraph My group (x)\n A --> B\n end",
  "typographic quotes": "flowchart LR\n A[“Hello (x)”] --> B",
  "an en dash in an arrow": "flowchart LR\n A –> B",
  "an em dash in an arrow": "flowchart LR\n A —> B",
  "an escaped arrow": "flowchart LR\n A --&gt; B",
  "a sequence arrow in a flowchart": "flowchart LR\n A -> B",
  "a fence inside the fence": "```mermaid\nflowchart LR\n A --> B\n```",
  "the language's name first": "mermaid\nflowchart LR\n A --> B",
  "paths in labels": "flowchart LR\n A[@scope/pkg] --> B[/v1/api]",
  "a pipe in a label": "flowchart LR\n A[a | b] --> B",
  "braces in a label": "flowchart LR\n A[Set {x}] --> B",
  "a semicolon in a message": "sequenceDiagram\n participant A as App (web)\n A->>B: call(x); then",
  "unquoted slices": 'pie title X\n Dogs : 3\n "Cats" : 4',
  "a comment written as in code": "flowchart LR\n A --> B // go\n B --> C",
};
for (const [name, source] of Object.entries(slips))
  test(`a diagram with ${name} is repaired`, async () => {
    assert.equal(await draws(source), undefined, "draws as written now");
    assert.ok(await repaired(source), JSON.stringify(repairDiagram(source)));
  });

test("repairs keep the words of a label", async () => {
  const [first] = repairDiagram('flowchart LR\n  A[Call foo(bar)] -->|yes (y)| B["Kept (x)"]\n  B --> C{{Six}}');
  assert.equal(first, 'flowchart LR\n  A["Call foo(bar)"] -->|"yes (y)"| B["Kept (x)"]\n  B --> C{{Six}}');
});

test("a diagram beyond repair is refused, never half drawn", async () => {
  for (const source of ["flowchart LR\n  A[Start --> B{", "not a diagram at all", ""])
    assert.equal((await draws(source)) ?? (await repaired(source)), undefined, source);
});

test("a chart's description is read, with the usual slips in its JSON", () => {
  const bar = '{"mark":"bar","data":{"values":[{"a":1,"url":"x"}]}}';
  assert.deepEqual(readChart(bar), { spec: JSON.parse(bar) });
  assert.deepEqual(readChart('{\n // bars\n "mark": "bar", /* x */ "title": "a // b, }",\n}'), {
    spec: { mark: "bar", title: "a // b, }" },
  });
  const broken = readChart('{"mark": ');
  assert.equal("problem" in broken && broken.problem, "syntax");
  assert.deepEqual(readChart("[1]"), { problem: "syntax" });
});

test("a chart never asks another computer for its data, nor leaves its own place in the page", () => {
  for (const spec of [
    { data: { url: "https://example.test/x.csv" }, mark: "bar" },
    { layer: [{ mark: "bar", data: { url: "file:///etc/passwd" } }] },
    { mark: "bar", transform: [{ lookup: "a", from: { data: { url: "//host/x.json" }, key: "a" } }] },
  ]) {
    const read = readChart(JSON.stringify(spec));
    assert.equal("problem" in read && read.problem, "remote", JSON.stringify(spec));
  }
  const read = readChart('{"mark":"bar","params":[{"name":"n","bind":{"input":"range","element":"#composer"}}]}');
  assert.ok("spec" in read);
  assert.doesNotMatch(JSON.stringify(read.spec), /composer/);
  assert.equal(chartHasControls(read.spec), true);
  assert.equal(chartHasControls({ mark: "bar", data: { values: [{ bind: { a: 1 } }] } }), false);
});

test("a saved figure is named after its title", () => {
  assert.equal(figureName("diagram", "gantt\n  title Launch plan: Q1/Q2\n"), "launch-plan-q1-q2");
  assert.equal(figureName("chart", '{"title": "Größe & Zahl"}'), "größe-zahl");
  assert.equal(figureName("diagram", "flowchart LR\n A --> B"), "diagram");
  assert.equal(figureName("chart", "{}"), "chart");
});
