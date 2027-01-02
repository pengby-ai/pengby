/** The side bar view: draws what the extension tells it, and says what the person does. */

import { changeFromWire, type Approval, type ChangedFile, type FromView, type Question, type Row, type ToView, type ViewState } from "../protocol.ts";
import { blocks, inline, place, type Block, type Inline } from "./markdown.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromView): void; getState(): unknown; setState(state: unknown): void };

const vscode = acquireVsCodeApi();
const say = (message: FromView) => vscode.postMessage(message);

type Child = Node | string | undefined | false;

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  properties: Partial<Omit<HTMLElementTagNameMap[K], "style" | "dataset">> & { data?: Record<string, string> } = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const { data, ...rest } = properties;
  const element = Object.assign(document.createElement(tag), rest);
  if (data) Object.assign(element.dataset, data);
  element.append(...children.filter((child): child is Node | string => !!child));
  return element;
}

const byId = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const log = byId<HTMLElement>("log");
const asks = byId<HTMLElement>("asks");
const chips = byId<HTMLElement>("chips");
const notice = byId<HTMLElement>("notice");
const status = byId<HTMLElement>("status");
const title = byId<HTMLElement>("title");
const about = byId<HTMLElement>("about");
const input = byId<HTMLTextAreaElement>("input");
const send = byId<HTMLButtonElement>("send");
const stop = byId<HTMLButtonElement>("stop");
const form = byId<HTMLFormElement>("composer");

let state: Omit<ViewState, "rows" | "text"> = {
  connection: "disconnected",
  running: false,
  approvals: [],
  questions: [],
  attachments: [],
};
const drawn = new Map<string, HTMLElement>();
const opened = new Set<string>();
/** Waiting messages being edited, by row. What was typed outlives a redraw, and the message itself. */
const edits = new Map<string, Edit>();
let writing: { element: HTMLElement; text: string; frame?: number } | undefined;
let editorOff = false;
/** The text of the message on its way. */
let sending = "";

/* Text */

function inlines(children: Inline[]): Node[] {
  return children.map((child) => {
    switch (child.type) {
      case "text":
        return document.createTextNode(child.text);
      case "code": {
        const found = place(child.text);
        const code = el("code", {}, child.text);
        if (!found) return code;
        return el("button", { type: "button", className: "place", title: "Open", onclick: () => say({ type: "open", ...found }) }, code);
      }
      case "strong":
      case "em":
        return el(child.type, {}, ...inlines(child.children));
      case "link": {
        const { href } = child;
        const found = place(href);
        if (/^https?:\/\//i.test(href))
          return el("button", { type: "button", className: "link", title: href, onclick: () => say({ type: "link", url: href }) }, ...inlines(child.children));
        if (found)
          return el("button", { type: "button", className: "link", title: href, onclick: () => say({ type: "open", ...found }) }, ...inlines(child.children));
        return el("span", { title: href }, ...inlines(child.children));
      }
    }
  });
}

function draw(block: Block): Node {
  switch (block.type) {
    case "paragraph":
      return el("p", {}, ...inlines(block.children));
    case "heading":
      return el(`h${Math.min(6, block.level + 2)}` as "h3", {}, ...inlines(block.children));
    case "code": {
      const copy = el("button", { type: "button", className: "copy" }, "Copy");
      copy.onclick = () => {
        void navigator.clipboard.writeText(block.text).then(() => {
          copy.textContent = "Copied";
          setTimeout(() => (copy.textContent = "Copy"), 1200);
        });
      };
      return el("div", { className: "code" }, el("div", { className: "bar" }, el("span", {}, block.language), copy), el("pre", {}, el("code", {}, block.text)));
    }
    case "list": {
      const items = block.items.map((item) => el("li", {}, ...inlines(item)));
      return block.ordered ? el("ol", { start: block.start }, ...items) : el("ul", {}, ...items);
    }
    case "quote":
      return el("blockquote", {}, ...block.children.map(draw));
    case "table":
      return el(
        "div",
        { className: "table" },
        el(
          "table",
          {},
          el("thead", {}, el("tr", {}, ...block.head.map((cell) => el("th", {}, ...inlines(cell))))),
          el("tbody", {}, ...block.rows.map((row) => el("tr", {}, ...row.map((cell) => el("td", {}, ...inlines(cell)))))),
        ),
      );
    case "rule":
      return el("hr");
  }
}

const markdown = (text: string) => blocks(text).map(draw);

function diffLines(lines: string[]): HTMLElement {
  const tone = (line: string) => (line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : line.startsWith("@@") ? "hunk" : "");
  return el("pre", { className: "diff" }, ...lines.map((line) => el("span", { className: tone(line) }, `${line}\n`)));
}

/* Rows */

function changed(row: string, file: ChangedFile): HTMLElement {
  const name = el("button", { type: "button", className: "link", title: "Compare in the editor", onclick: () => say({ type: "diff", row, file: file.file }) }, file.file);
  return el(
    "div",
    { className: "change" },
    el("div", { className: "bar" }, name, el("span", { className: "add" }, `+${file.additions}`), el("span", { className: "del" }, `−${file.deletions}`)),
    file.lines.length > 0 && diffLines(file.lines),
    file.cut && el("p", { className: "quiet" }, "The rest is in the editor's comparison."),
  );
}

type Message = Extract<Row, { kind: "user" }>;

interface Edit {
  chat?: string;
  element: HTMLElement;
  /** Shows the message as it is now, or with none that it is gone. */
  show(message?: Message): void;
  /** The server answered: with a problem, what was typed stays. */
  answer(problem?: string): void;
}

/** Turns a waiting message into a box to rewrite it in. */
function startEdit(message: Message): void {
  let now: Message | undefined = message;
  let problem = "";
  let saving = false;
  const field = el("textarea", { rows: 1, value: message.text, ariaLabel: "Rewrite this message" });
  const hint = el("p", { className: "quiet", role: "status" });
  const save = el("button", { type: "button", className: "primary", onclick: () => submit() }, "Save");
  const cancel = el("button", { type: "button", className: "secondary", onclick: () => close() }, "Cancel");
  const element = el("div", { className: "row user editing" }, field, hint, el("div", { className: "buttons" }, cancel, save));
  const draw = () => {
    const late = !now?.waiting;
    hint.textContent = late ? `${problem || "It is too late to change this message."} Copy your edit to send it again.` : problem;
    hint.hidden = !hint.textContent;
    hint.classList.toggle("problem", !!hint.textContent);
    save.hidden = late;
    save.disabled = saving || !field.value.trim();
  };
  const close = () => {
    edits.delete(message.id);
    // Another chat is shown by now: this one is drawn whole when it is back.
    if (!drawn.has(message.id)) return;
    if (now) put(now);
    else {
      element.remove();
      drawn.delete(message.id);
      drawState();
    }
    input.focus();
  };
  const submit = () => {
    if (save.hidden || save.disabled) return;
    if (field.value === now?.text) return close();
    saving = true;
    problem = "";
    draw();
    say({ type: "edit", row: message.id, text: field.value });
  };
  field.addEventListener("input", () => {
    fit(field);
    draw();
  });
  field.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      submit();
    } else if (event.key === "Escape") close();
  });
  draw();
  edits.set(message.id, {
    chat: state.chat?.id,
    element,
    show(message) {
      now = message;
      draw();
    },
    answer(answer) {
      if (!answer) return close();
      saving = false;
      problem = answer;
      draw();
    },
  });
  put(message);
  fit(field);
  field.focus();
}

function messageElement(message: Message): HTMLElement {
  const edit = edits.get(message.id);
  if (edit) {
    edit.show(message);
    return edit.element;
  }
  const actions = el(
    "span",
    { className: "actions" },
    el("button", { type: "button", ariaLabel: "Edit this message", onclick: () => startEdit(message) }, "Edit"),
    el(
      "button",
      {
        type: "button",
        ariaLabel: "Remove this message",
        onclick: () => {
          tell("");
          for (const button of actions.querySelectorAll("button")) button.disabled = true;
          say({ type: "remove", row: message.id });
          // The row goes, and would take the keyboard with it.
          input.focus();
        },
      },
      "Remove",
    ),
  );
  return el(
    "div",
    { className: "row user" },
    el("div", { className: "text" }, message.text),
    message.waiting && el("div", { className: "waiting quiet" }, el("span", {}, "Waiting for its turn"), actions),
  );
}

function rowElement(row: Row): HTMLElement {
  switch (row.kind) {
    case "user":
      return messageElement(row);
    case "assistant":
      return el("div", { className: "row assistant" }, ...markdown(row.text));
    case "error":
      return el("div", { className: "row error", role: "alert" }, row.text);
    case "note":
      return el("div", { className: "row quiet" }, row.text);
    case "tool": {
      const mark = { running: "◌", done: "✓", failed: "✕" }[row.state];
      const label = row.background ? "working in background" : row.state;
      const more = [row.about, row.background && "Working in background"].filter(Boolean).join(" · ");
      const details = el(
        "details",
        { className: `row tool ${row.state}`, open: opened.has(row.id) || row.files.length > 0 },
        el(
          "summary",
          {},
          el("span", { className: "mark", ariaLabel: label, title: label }, mark),
          el("span", { className: "name" }, row.name),
          el("span", { className: "target", title: row.target }, row.target),
          more && el("span", { className: "about", title: more }, more),
        ),
        ...row.files.map((file) => changed(row.id, file)),
        !row.files.length && row.output && el("pre", { className: "output" }, row.output),
      );
      details.addEventListener("toggle", () => (details.open ? opened.add(row.id) : opened.delete(row.id)));
      return details;
    }
  }
}

/** Keeps the end in sight while it is, and leaves a person who scrolled up where they are. */
function following(change: () => void): void {
  const near = log.scrollHeight - log.scrollTop - log.clientHeight < 60;
  change();
  if (near) log.scrollTop = log.scrollHeight;
}

function put(row: Row): void {
  const element = rowElement(row);
  const before = drawn.get(row.id);
  drawn.set(row.id, element);
  if (before === element) return;
  if (before) before.replaceWith(element);
  else if (writing) writing.element.before(element);
  else log.append(element);
}

/** Puts back an edit whose message is gone. */
function orphan(id: string, edit: Edit): void {
  edit.show();
  drawn.set(id, edit.element);
  log.append(edit.element);
}

function write(text: string): void {
  if (!writing) {
    writing = { element: el("div", { className: "row assistant writing" }), text: "" };
    log.append(writing.element);
  }
  const current = writing;
  current.text += text;
  current.frame ??= requestAnimationFrame(() => {
    current.frame = undefined;
    following(() => current.element.replaceChildren(...markdown(current.text)));
  });
}

function written(): void {
  if (!writing) return;
  if (writing.frame) cancelAnimationFrame(writing.frame);
  writing.element.remove();
  writing = undefined;
}

/* What waits for an answer */

function approvalCard(approval: Approval): HTMLElement {
  const buttons = approval.choices.map((choice) =>
    el(
      "button",
      {
        type: "button",
        className: choice.tone === "allow" ? "primary" : "secondary",
        title: choice.covers ? `Covers:\n${choice.covers}` : "",
        onclick: () => {
          for (const button of buttons) button.disabled = true;
          say({ type: "approve", id: approval.id, choice: choice.id });
        },
      },
      choice.label,
    ),
  );
  return el(
    "section",
    { className: "ask", ariaLabel: approval.title, data: { id: approval.id } },
    el("h3", {}, approval.title),
    el("pre", { className: "subject" }, approval.subject),
    approval.lines.length > 0 && diffLines(approval.lines),
    approval.reason && el("p", { className: "quiet" }, approval.reason),
    el("div", { className: "buttons" }, ...buttons),
  );
}

function questionCard(question: Question): HTMLElement {
  const answer = (text: string) => text && say({ type: "answer", id: question.id, text });
  const field = el("input", { type: "text", placeholder: "Your answer", ariaLabel: "Your answer" });
  const boxes = question.multiple ? question.choices.map((choice) => el("input", { type: "checkbox", value: choice })) : [];
  const given = () => [...boxes.filter((box) => box.checked).map((box) => box.value), field.value.trim()].filter(Boolean).join(", ");
  const typed = el(
    "form",
    {
      className: "typed",
      onsubmit: (event: SubmitEvent) => {
        event.preventDefault();
        answer(given());
      },
    },
    question.custom && field,
    el("button", { type: "submit", className: "primary" }, "Answer"),
  );
  return el(
    "section",
    { className: "ask", ariaLabel: "Question", data: { id: question.id } },
    ...markdown(question.prompt),
    el(
      "div",
      { className: question.multiple ? "boxes" : "buttons" },
      ...(question.multiple
        ? question.choices.map((choice, index) => el("label", {}, boxes[index], ...inlines(inline(choice))))
        : question.choices.map((choice) => el("button", { type: "button", className: "secondary", onclick: () => answer(choice) }, choice))),
    ),
    (question.custom || question.multiple) && typed,
  );
}

function drawAsks(): void {
  const wanted = [...state.approvals.map((ask) => ask.id), ...state.questions.map((ask) => ask.id)];
  const have = new Map([...asks.children].map((card) => [(card as HTMLElement).dataset.id, card]));
  for (const [id, card] of have) if (!id || !wanted.includes(id)) card.remove();
  // A card that stays keeps what was typed into it.
  for (const ask of state.approvals) if (!have.has(ask.id)) asks.append(approvalCard(ask));
  for (const ask of state.questions) if (!have.has(ask.id)) asks.append(questionCard(ask));
}

/* The rest */

function drawChips(): void {
  chips.replaceChildren(
    ...state.attachments.map((attachment) =>
      el(
        "span",
        { className: "chip", title: attachment.label },
        el("span", {}, attachment.label),
        el("button", { type: "button", ariaLabel: `Remove ${attachment.label}`, onclick: () => say({ type: "detach", id: attachment.id }) }, "×"),
      ),
    ),
    ...(state.editor
      ? [
          el(
            "button",
            {
              type: "button",
              className: `chip editor${editorOff ? " off" : ""}`,
              ariaPressed: String(!editorOff),
              title: editorOff ? "Not told to the chat. Click to tell it." : "The chat is told what the editor shows. Click to leave it out.",
              onclick: () => {
                editorOff = !editorOff;
                drawChips();
              },
            },
            state.editor,
          ),
        ]
      : []),
  );
}

function drawState(): void {
  title.textContent = state.chat?.title || "New chat";
  title.title = title.textContent;
  about.textContent = [state.chat?.engine, state.chat?.model, state.chat?.effort].filter(Boolean).join(" · ");
  about.title = about.textContent;
  about.hidden = !about.textContent;
  const words = { connected: "", starting: "Starting Pengby…", disconnected: state.detail ?? "Not connected" }[state.connection];
  status.replaceChildren(
    ...(words ? [el("span", {}, words)] : []),
    ...(state.connection === "disconnected" ? [el("button", { type: "button", className: "secondary", onclick: () => say({ type: "connect" }) }, "Connect")] : []),
  );
  status.hidden = !words;
  stop.hidden = !state.running;
  send.textContent = state.running ? "Steer" : "Send";
  send.title = state.running ? "The agent reads it before its next step" : "";
  document.body.classList.toggle("running", state.running);
  document.body.classList.toggle("changeable", !!state.changeable);
  document.body.classList.toggle("empty", !drawn.size && !writing);
  drawAsks();
  drawChips();
}

function tell(text: string): void {
  notice.textContent = text;
  notice.hidden = !text;
}

window.addEventListener("message", (event: MessageEvent<ToView>) => {
  const message = event.data;
  switch (message.type) {
    case "state": {
      const { type: _, rows, text, ...rest } = message;
      const typing = document.activeElement;
      state = rest;
      written();
      drawn.clear();
      log.replaceChildren();
      rows.forEach(put);
      // An edit whose message went away meanwhile is still the person's to keep.
      for (const [id, edit] of edits) if (edit.chat === state.chat?.id && !drawn.has(id)) orphan(id, edit);
      if (typing instanceof HTMLElement && log.contains(typing)) typing.focus();
      if (text) write(text);
      log.scrollTop = log.scrollHeight;
      drawState();
      break;
    }
    case "row":
      following(() => {
        // The answer that was being written is this row now.
        if (message.row.kind === "assistant" && !drawn.has(message.row.id)) written();
        put(message.row);
      });
      drawState();
      break;
    case "gone": {
      const edit = edits.get(message.row);
      if (edit) edit.show();
      else {
        drawn.get(message.row)?.remove();
        drawn.delete(message.row);
      }
      drawState();
      break;
    }
    case "changed": {
      const edit = edits.get(message.row);
      if (edit) edit.answer(message.problem);
      else if (message.problem) {
        tell(message.problem);
        for (const button of drawn.get(message.row)?.querySelectorAll("button") ?? []) button.disabled = false;
      }
      break;
    }
    case "delta":
      write(message.text);
      document.body.classList.remove("empty");
      break;
    case "update": {
      const change = changeFromWire(message.change);
      if (change.running === false) written();
      if ("editor" in change && change.editor !== state.editor) editorOff = false;
      following(() => {
        state = { ...state, ...change };
        drawState();
      });
      break;
    }
    case "notice":
      tell(message.text);
      send.disabled = false;
      break;
    case "sent":
      // What was written while the message was on its way stays.
      input.value = input.value.startsWith(sending) ? input.value.slice(sending.length) : input.value;
      vscode.setState({ draft: input.value });
      send.disabled = false;
      editorOff = false;
      fit();
      drawChips();
      log.scrollTop = log.scrollHeight;
      break;
    case "focus":
      input.focus();
      break;
  }
});

function fit(field = input): void {
  field.style.height = "auto";
  field.style.height = `${Math.min(field.scrollHeight, 220)}px`;
}

input.addEventListener("input", () => {
  fit();
  vscode.setState({ draft: input.value });
});
input.addEventListener("keydown", (event) => {
  // Enter that ends a composition (Japanese, Chinese, Korean) picks a word.
  if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    form.requestSubmit();
  } else if (event.key === "Escape" && state.running && !input.value) {
    say({ type: "stop" });
  }
});
form.addEventListener("submit", (event) => {
  event.preventDefault();
  if (send.disabled || (!input.value.trim() && !state.attachments.length)) return;
  tell("");
  // Until the extension says it went: a failed one keeps its text.
  send.disabled = true;
  sending = input.value;
  say({ type: "send", text: sending, editor: !editorOff });
});
stop.addEventListener("click", () => say({ type: "stop" }));

const saved = vscode.getState() as { draft?: string } | undefined;
if (saved?.draft) input.value = saved.draft;
fit();
say({ type: "ready" });
