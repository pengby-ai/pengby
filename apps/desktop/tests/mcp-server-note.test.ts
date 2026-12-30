import { test } from "node:test";
import assert from "node:assert/strict";
import { mcpServerNote } from "../src/renderer/mcp-server-note";

test("a failed server's reason reads as Pengby wrote it, a server's own words as they are", () => {
  assert.deepEqual(
    mcpServerNote({ status: "failed", detail: "Its URL is not a web address (http or https) with a host." }),
    { text: "Its URL is not a web address (http or https) with a host.", quiet: false },
  );
  assert.deepEqual(
    mcpServerNote({ status: "failed", detail: "Its URL names an environment variable that is not set: DOCS_HOST." }),
    { text: "Its URL names an environment variable that is not set: DOCS_HOST.", quiet: false },
  );
  assert.deepEqual(
    mcpServerNote({ status: "failed", detail: "Its URL names environment variables that are not set: A, B." }),
    { text: "Its URL names environment variables that are not set: A, B.", quiet: false },
  );
  assert.deepEqual(mcpServerNote({ status: "failed", detail: "connection failed: cannot reach http://x/" }), {
    text: "connection failed: cannot reach http://x/",
    quiet: false,
  });
});

test("a working server says only what it left out, quietly", () => {
  assert.equal(mcpServerNote({ status: "connected", detail: "3 tools discovered" }), undefined);
  assert.deepEqual(
    mcpServerNote({
      status: "connected",
      detail: '3 tools discovered; left out as not valid MCP tools: "broken", "odd" +1',
    }),
    { text: 'Left out as not valid MCP tools: "broken", "odd" +1', quiet: true },
  );
  assert.equal(mcpServerNote({ status: "connecting", detail: null }), undefined);
});

test("a server that waits for its program, its folder or its next try says so", () => {
  const says = (detail: string) => mcpServerNote({ status: "failed", detail })?.text;
  assert.equal(
    says("connection failed: cannot start uvx: it is not installed, or not in a folder Pengby looks in. Pengby starts this server once it is there."),
    "Pengby cannot find uvx. The server starts by itself once it is there.",
  );
  assert.equal(
    says("connection failed: cannot start /opt/my server: there is no such program. Pengby starts this server once it is there."),
    "Pengby cannot find /opt/my server. The server starts by itself once it is there.",
  );
  assert.equal(
    says('MCP server "a" could not start: folder /Volumes/work does not exist (it may have been moved, deleted, or unmounted). Pengby starts this server once it is there.'),
    "The folder /Volumes/work does not exist. The server starts by itself once it is there.",
  );
  assert.equal(says("Transport closed; reconnecting"), "The connection closed. Pengby is connecting again.");
  assert.equal(says("Transport closed. Next try in 8 s."), "The connection closed. Pengby tries again in 8 s.");
  assert.equal(
    says("The server is busy and asked Pengby to wait. Next try in 2 min."),
    "The server is busy. Pengby tries again in 2 min.",
  );
  assert.equal(says("connection failed: refused. Next try in 30 s."), "connection failed: refused. Pengby tries again in 30 s.");
});
