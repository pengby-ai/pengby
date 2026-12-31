import test from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";

/*
 * Rows, chats, projects and connections go away while something is still
 * under way with them. TypeScript's `!` says that one is there without a
 * look, and what comes then is "Cannot read properties of undefined" in a
 * banner. So in the app's source none of these is asserted:
 *
 *  - what `find` gives: the item may have left the list since;
 *  - what a signal or a memo gives now: it may have changed since the check;
 *  - the connection: a project can close at any moment.
 *
 * Draw such rows with `KeyedRows`, keep a value once it is read, or leave the
 * action undone.
 */
function asserted(source: ts.SourceFile): ts.NonNullExpression[] {
  const found: ts.NonNullExpression[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isNonNullExpression(node) && mayBeGone(node.expression)) found.push(node);
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}
function mayBeGone(value: ts.Expression): boolean {
  if (ts.isParenthesizedExpression(value)) return mayBeGone(value.expression);
  if (ts.isCallExpression(value)) {
    if (ts.isIdentifier(value.expression)) return value.arguments.length === 0;
    return ts.isPropertyAccessExpression(value.expression) && /^find(Last)?$/.test(value.expression.name.text);
  }
  const name = ts.isPropertyAccessExpression(value) ? value.name.text : ts.isIdentifier(value) ? value.text : "";
  return name === "connection";
}
const parse = (path: string, text: string) =>
  ts.createSourceFile(path, text, ts.ScriptTarget.Latest, true, path.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);

test("nothing that can go away at any moment is asserted to be there", () => {
  const files = readdirSync("src", { recursive: true, withFileTypes: true }).filter((item) => item.isFile() && /\.tsx?$/.test(item.name));
  assert.ok(files.length > 200, "the source is where it was");
  const found = files.flatMap((item) => {
    const path = join(item.parentPath, item.name);
    const source = parse(path, readFileSync(path, "utf8"));
    return asserted(source).map(
      (node) => `${relative(".", path)}:${source.getLineAndCharacterOfPosition(node.getStart()).line + 1} ${node.getText()}`,
    );
  });
  assert.deepEqual(found, []);
});

test("the guard knows each of them, and leaves a plain lookup alone", () => {
  const count = (text: string) => asserted(parse("row.tsx", text)).length;
  for (const text of [
    "const row = rows().find((item) => item.id === id)!;",
    "const view = <For each={ids()}>{(id) => <Row row={rows.findLast((item) => item.id === id)!} />}</For>;",
    "open(project()!.location.id);",
    "open((project())!);",
    "send(app.state.connection!.id);",
    "send(connection!);",
  ])
    assert.equal(count(text), 1, text);
  for (const text of [
    "const row = rows().find((item) => item.id === id);",
    "const next = queue.shift()!;",
    "if (marks.has(key)) use(marks.get(key)!);",
    'const root = document.getElementById("root")!;',
  ])
    assert.equal(count(text), 0, text);
});
