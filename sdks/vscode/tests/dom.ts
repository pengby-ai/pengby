/** The built view in a page of its own: as much of a browser's document as it uses, and what it said to the extension. */

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createContext, runInContext } from "node:vm";
// @ts-expect-error -- a build script, without types
import { root } from "../build/vsix.mjs";
import { toWire, type FromView, type ToView, type ViewState } from "../src/protocol.ts";

type Listener = (event: Record<string, unknown>) => void;

export class Element {
  parent?: Element;
  children: (Element | string)[] = [];
  className = "";
  value = "";
  hidden = false;
  disabled = false;
  onclick?: Listener;
  readonly dataset: Record<string, string> = {};
  readonly style: Record<string, string> = {};
  readonly scrollHeight = 0;
  private readonly listeners = new Map<string, Listener[]>();

  constructor(
    readonly tag: string,
    private readonly page: { activeElement?: Element },
  ) {}

  get classList() {
    const names = () => this.className.split(" ").filter(Boolean);
    return {
      contains: (name: string) => names().includes(name),
      toggle: (name: string, on: boolean) => void (this.className = [...names().filter((one) => one !== name), ...(on ? [name] : [])].join(" ")),
    };
  }

  get elements(): Element[] {
    return this.children.flatMap((child) => (typeof child === "string" ? [] : [child, ...child.elements]));
  }

  get textContent(): string {
    return this.children.map((child) => (typeof child === "string" ? child : child.textContent)).join("");
  }

  set textContent(text: string) {
    this.replaceChildren(...(text ? [text] : []));
  }

  append(...added: (Element | string)[]): void {
    for (const child of added) {
      if (typeof child !== "string") {
        child.remove();
        child.parent = this;
      }
      this.children.push(child);
    }
  }

  replaceChildren(...added: (Element | string)[]): void {
    for (const child of [...this.children]) if (typeof child !== "string") child.remove();
    this.children = [];
    this.append(...added);
  }

  /** Taken out of the page, it loses the keyboard, as in a browser. */
  remove(): void {
    const { activeElement } = this.page;
    if (activeElement && this.contains(activeElement)) this.page.activeElement = undefined;
    if (this.parent) this.parent.children = this.parent.children.filter((child) => child !== this);
    this.parent = undefined;
  }

  replaceWith(other: Element): void {
    const { parent } = this;
    if (!parent) return;
    other.remove();
    parent.children = parent.children.map((child) => (child === this ? other : child));
    this.remove();
    other.parent = parent;
  }

  contains(other: Element): boolean {
    return other === this || this.elements.includes(other);
  }

  querySelectorAll(tag: string): Element[] {
    return this.elements.filter((element) => element.tag === tag);
  }

  addEventListener(type: string, listener: Listener): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  focus(): void {
    this.page.activeElement = this;
  }

  /* What a person does */

  click(): void {
    if (!this.disabled && !this.hidden) this.onclick?.({});
  }

  type(text: string): void {
    this.value = text;
    for (const listener of this.listeners.get("input") ?? []) listener({});
  }

  press(key: string, more: Record<string, unknown> = {}): void {
    for (const listener of this.listeners.get("keydown") ?? []) listener({ key, preventDefault() {}, ...more });
  }
}

const IDS = ["log", "asks", "chips", "notice", "status", "title", "about", "input", "send", "stop", "composer"];

export class View {
  readonly said: FromView[] = [];
  readonly page: { activeElement?: Element; body: Element };
  private readonly parts: Map<string, Element>;
  private receive: Listener = () => {};

  constructor() {
    const page = { activeElement: undefined } as unknown as View["page"];
    page.body = new Element("body", page);
    this.page = page;
    this.parts = new Map(IDS.map((id) => [id, new Element(id === "input" ? "textarea" : "div", page)]));
    page.body.append(...this.parts.values());
    const document = Object.assign(page, {
      getElementById: (id: string) => this.parts.get(id),
      createElement: (tag: string) => new Element(tag, page),
      createTextNode: (text: string) => text,
    });
    const context = createContext({
      document,
      HTMLElement: Element,
      requestAnimationFrame: (draw: () => void) => (draw(), 0),
      cancelAnimationFrame() {},
      acquireVsCodeApi: () => ({ postMessage: (message: FromView) => this.said.push(JSON.parse(JSON.stringify(message))), getState() {}, setState() {} }),
      addEventListener: (_: string, listener: Listener) => (this.receive = listener),
    });
    context.window = context;
    runInContext(readFileSync(join(root, "dist/webview.js"), "utf8"), context);
  }

  get(id: string): Element {
    return this.parts.get(id)!;
  }

  /** Hands the view a message as it arrives there. */
  tell(message: ToView): void {
    this.receive({ data: JSON.parse(JSON.stringify(toWire(message))) });
  }

  show(state: Partial<ViewState>): void {
    this.tell({ type: "state", connection: "connected", rows: [], running: false, text: "", approvals: [], questions: [], attachments: [], ...state });
  }

  /** The rows, as text. */
  get rows(): string[] {
    return this.get("log").children.map((row) => (typeof row === "string" ? row : row.textContent));
  }

  button(text: string, within = this.get("log")): Element {
    const found = within.querySelectorAll("button").find((button) => button.textContent === text && !button.hidden);
    if (!found) throw new Error(`There is no button ${text} in ${within.textContent}`);
    return found;
  }
}
