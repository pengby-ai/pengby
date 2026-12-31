// JavaScript the driver runs inside the page. Plain strings, like the agent
// cursor's: a bundler may rewrite a function's own source with helpers the
// page does not have.

/** The most of a page's text one look brings back. */
export const TEXT_LIMIT = 200_000;

/**
 * A document's address and visible text. `innerText` stops at shadow roots,
 * where component libraries draw their menus and toasts, so each open one is
 * read as well. An element that is not rendered would answer with its hidden
 * text; those are left out.
 */
export const readText = String.raw`(() => {
  const parts = [document.body?.innerText ?? ""];
  const visit = (root) => {
    for (const host of root.querySelectorAll("*")) {
      if (!host.shadowRoot) continue;
      if (host.checkVisibility?.() !== false)
        for (const node of host.shadowRoot.childNodes) {
          if (node.nodeType === Node.TEXT_NODE) parts.push(node.data);
          else if (node.innerText && !/^(style|script|template)$/.test(node.localName) && node.checkVisibility?.() !== false)
            parts.push(node.innerText);
        }
      visit(host.shadowRoot);
    }
  };
  visit(document);
  const text = parts.join("\n");
  return { url: location.href, text: text.slice(0, ${TEXT_LIMIT}), length: text.length, loading: document.readyState === "loading" };
})()`;

/**
 * Scrolls what a wheel at the middle of the viewport would scroll, without
 * waiting for a frame to be drawn: the innermost scroller there that can still
 * move, else the page. The page hears a wheel event first and may handle it
 * itself. Answers "frame" when a frame of another site is in the way, unless
 * `past` says to scroll what is around it.
 */
export const scrollPage = (deltaX: number, deltaY: number, past: boolean) => String.raw`(() => {
  const dx = ${deltaX}, dy = ${deltaY};
  let view = window, x = innerWidth / 2, y = innerHeight / 2;
  let target = document.elementFromPoint(x, y) ?? document.documentElement;
  for (;;) {
    const inner = target.shadowRoot?.elementFromPoint(x, y);
    if (inner && inner !== target) { target = inner; continue; }
    if (!/^i?frame$/.test(target.localName)) break;
    let page = null;
    try { page = target.contentDocument; } catch {}
    if (!page?.documentElement) { if (${past}) break; return "frame"; }
    const box = target.getBoundingClientRect();
    x -= box.x + target.clientLeft;
    y -= box.y + target.clientTop;
    view = page.defaultView;
    target = page.elementFromPoint(x, y) ?? page.documentElement;
  }
  const wheel = new view.WheelEvent("wheel", { bubbles: true, cancelable: true, composed: true, view, clientX: x, clientY: y, deltaX: dx, deltaY: dy });
  if (!target.dispatchEvent(wheel)) return "handled";
  const moves = (overflow) => /auto|scroll|overlay/.test(overflow);
  const shift = (element, left, top) => {
    const from = [element.scrollLeft, element.scrollTop];
    element.scrollBy({ left, top, behavior: "instant" });
    return element.scrollLeft !== from[0] || element.scrollTop !== from[1];
  };
  for (let node = target; node; ) {
    const page = node.ownerDocument;
    const root = page.scrollingElement ?? page.documentElement;
    if (node !== root && node !== page.documentElement) {
      const style = page.defaultView.getComputedStyle(node);
      if (shift(node, moves(style.overflowX) ? dx : 0, moves(style.overflowY) ? dy : 0)) return "scrolled";
      node = node.assignedSlot ?? node.parentElement ?? node.getRootNode().host ?? page.documentElement;
      continue;
    }
    // The viewport takes its overflow from <html>, or from <body> when that says nothing.
    const html = page.defaultView.getComputedStyle(page.documentElement);
    const body = page.body && page.defaultView.getComputedStyle(page.body);
    const flow = (name) => (html[name] === "visible" && body ? body : html)[name];
    const free = (name) => !/hidden|clip/.test(flow(name));
    if (shift(root, free("overflowX") ? dx : 0, free("overflowY") ? dy : 0)) return "scrolled";
    node = page.defaultView.frameElement;
  }
  return "still";
})()`;

/**
 * Selects everything in a focused rich text editor, so the editor's own idea of
 * the caret is inside it. Answers whether the editor has the focus.
 */
export const selectEditor = String.raw`function() {
  this.ownerDocument.getSelection()?.setBaseAndExtent(this, 0, this, this.childNodes.length);
  const active = this.getRootNode().activeElement;
  return !!active && (active === this || active.contains(this));
}`;

/**
 * Lets an editor catch up with its last key. It learns where the caret went
 * from an event the browser sends after the key, and drops or misplaces text
 * that overtakes that event, as it does in a tab that is slow to draw.
 */
export const settleEditor = String.raw`function() {
  return new Promise((done) => {
    const late = setTimeout(done, 100);
    requestAnimationFrame(() => setTimeout(() => { clearTimeout(late); done(); }));
  });
}`;

/**
 * What a field holds, and what the element with the focus holds: an editor
 * that opens on its first click puts the real field in place of the one that
 * was clicked. Never reads a password.
 */
export const readField = String.raw`function() {
  const read = (field) => field.type === "password" ? null : String(field.value ?? field.innerText ?? field.textContent ?? "");
  const editable = (field) => field.isContentEditable || /^(input|textarea)$/.test(field.localName);
  let active = this.ownerDocument.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return { own: read(this), active: active && editable(active) ? read(active) : null };
}`;
