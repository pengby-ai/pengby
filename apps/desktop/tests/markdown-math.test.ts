import test from "node:test";
import assert from "node:assert/strict";
import { projectMarkdown } from "../src/renderer/markdown-project";
import { closedFence, looksLikeMath } from "../src/renderer/markdown-math";

const html = (text: string) => projectMarkdown(undefined, text, false).blocks.map((block) => block.html).join("");
const inline = (tex: string) => `<code class="language-math-inline">${tex}</code>`;
const display = (tex: string) => `<code class="language-math-display">${tex}</code>`;

test("the four ways to write a formula are found, in a line and on their own", () => {
  assert.equal(html("So $e^{i\\pi}+1=0$ holds."), `<p>So ${inline("e^{i\\pi}+1=0")} holds.</p>\n`);
  assert.equal(html("So \\(a_b\\) holds."), `<p>So ${inline("a_b")} holds.</p>\n`);
  assert.equal(html("$$\n\\frac{a}{b}\n$$"), `<p>${display("\\frac{a}{b}")}</p>\n`);
  assert.equal(html("\\[\nx < y\n\\]"), `<p>${display("x &lt; y")}</p>\n`);
  assert.equal(html("Then $$x^2$$ follows"), `<p>Then ${display("x^2")} follows</p>\n`);
  assert.equal(html("```math\nx^2\n```"), `<p>${display("x^2")}</p>\n`);
  // Right after its introduction, without a blank line between them.
  assert.equal(html("Sum:\n$$\nx_1 + *y*\n$$\nDone."), `<p>Sum:</p>\n<p>${display("x_1 + *y*")}</p>\n<p>Done.</p>\n`);
});

test("a formula works inside lists, tables, quotes and emphasis", () => {
  assert.match(html("- let $n-1$ be odd"), /<li>let <code class="language-math-inline">n-1<\/code> be odd<\/li>/);
  assert.match(html("| a |\n| - |\n| $x^2$ |"), /<td><code class="language-math-inline">x\^2<\/code><\/td>/);
  assert.match(html("> $$x = 1$$"), /<blockquote>\n<p><code class="language-math-display">x = 1<\/code><\/p>/);
  assert.match(html("**bold $x_1$**"), /<strong>bold <code class="language-math-inline">x_1<\/code><\/strong>/);
});

test("money, shell and patterns keep their dollar signs", () => {
  for (const text of [
    "It costs $5 and $10 a month.",
    "From US$5 to US$6",
    "Pay $20/month or 30$ now",
    "Set $HOME and $PATH first",
    "echo $HOME/bin:$PATH",
    "kill $$ and echo $$ again",
    "between $5-$10",
    "a 3$ bill and a 5$ bill",
    "$ npm install && $ npm test",
    "Escaped \\$x^2\\$ stays",
  ])
    assert.doesNotMatch(html(text), /language-math/, text);
  assert.doesNotMatch(html("see \\[link\\] and \\(note\\)"), /language-math/);
  // Code is never read for formulas.
  assert.equal(html("`$x^2$`"), "<p><code>$x^2$</code></p>\n");
  assert.equal(html("```sh\necho $x^2$\n```"), '<pre><code class="language-sh">echo $x^2$\n</code></pre>\n');
});

test("what lies between two marks reads as a formula or as prose", () => {
  for (const text of ["x", "n-1", "f(x)", "12", "\\text{if even} x", "a = b", "\\alpha", "P(A \\mid B)", "O(n \\log n)"])
    assert.equal(looksLikeMath(text), true, text);
  for (const text of ["", " ", "PATH", "note", "5 for lunch and 3", "one = two and three words"])
    assert.equal(looksLikeMath(text), false, text);
});

test("a formula still being written stays together as code", () => {
  assert.equal(html("$$\n\\frac{a_1}{*b"), '<pre><code class="language-math-open">\\frac{a_1}{*b</code></pre>\n');
  // Never past a blank line, so a stray mark cannot take the rest of a reply with it.
  assert.doesNotMatch(html("$$\nx^2\n\nNext paragraph"), /language-math/);
});

test("a diagram's language says while its fence is open", () => {
  assert.match(html("```mermaid\nflowchart LR"), /class="language-mermaid-writing"/);
  assert.match(html("```mermaid\nflowchart LR\n```"), /class="language-mermaid"/);
  assert.match(html("```vega-lite title\n{"), /class="language-vega-lite-writing"/);
  assert.match(html("```ts\nconst a"), /class="language-ts"/);
  assert.equal(closedFence("````md\n```\n"), false);
  assert.equal(closedFence("````md\n```\n````\n"), true);
  assert.equal(closedFence("```"), false);
});
