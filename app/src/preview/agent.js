// What an agent does in a page. The body of an async function with `operation` and `input`, run
// in the shell's own world: it shares the page's document but none of its objects. Events made
// here are not trusted ones, so what a browser does by itself on a key is done here too.
const MAX_TEXT = 20000;
const MAX_NODES = 1500;
const refs = (window.__zeruxRefs ??= { next: 1, byRef: new Map(), byNode: new WeakMap() });

// --- what is on the page --------------------------------------------------------------------
const documentsIn = (root) => {
  const found = [root];
  for (const frame of root.querySelectorAll("iframe,frame")) {
    // Another site's frame has no document for us.
    if (frame.contentDocument) found.push(...documentsIn(frame.contentDocument));
  }
  return found;
};
const everyRoot = () => {
  const roots = documentsIn(document);
  for (let i = 0; i < roots.length; i++) {
    for (const element of roots[i].querySelectorAll("*")) if (element.shadowRoot) roots.push(element.shadowRoot);
  }
  return roots;
};
const viewOf = (element) => element.ownerDocument.defaultView ?? window;
// A page without the keyboard moves its focus with focusin and focusout only. Forms also wait for
// focus and blur, which come before those, so they are made up where WebKit left them out.
for (const { defaultView: view } of documentsIn(document)) {
  if (!view || view.__zeruxFocus) continue;
  view.__zeruxFocus = true;
  let told = null;
  for (const [type, after] of [["focus", "focusin"], ["blur", "focusout"]]) {
    view.addEventListener(type, (event) => (told = event.composedPath()[0]), true);
    view.addEventListener(after, (event) => {
      const element = event.composedPath()[0];
      if (told !== element) element.dispatchEvent(new view.FocusEvent(type, { composed: true, relatedTarget: event.relatedTarget }));
      told = null;
    }, true);
  }
}
const isShown = (element) => {
  const style = viewOf(element).getComputedStyle(element);
  if (style.visibility !== "visible" || style.display === "none") return false;
  if (style.display === "contents") return true;
  const rect = element.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
};
const squash = (text) => (text ?? "").replace(/\s+/g, " ").trim();

const INPUT_ROLES = { button: "button", submit: "button", reset: "button", image: "button", checkbox: "checkbox", radio: "radio", range: "slider", number: "spinbutton", search: "searchbox", file: "file" };
const ROLES = { BUTTON: "button", SUMMARY: "button", TEXTAREA: "textbox", NAV: "navigation", MAIN: "main", ASIDE: "complementary", DIALOG: "dialog", FORM: "form", UL: "list", OL: "list", LI: "listitem", TABLE: "table", TR: "row", TD: "cell", TH: "columnheader", IMG: "img", IFRAME: "iframe", OPTION: "option", ARTICLE: "article", VIDEO: "video", FIELDSET: "group", PROGRESS: "progressbar" };
const roleOf = (element) => {
  const own = element.getAttribute("role")?.split(" ")[0];
  if (own) return own;
  const tag = element.tagName;
  if (/^H[1-6]$/.test(tag)) return "heading";
  if (tag === "A") return element.hasAttribute("href") ? "link" : "";
  if (tag === "INPUT") return element.type === "hidden" ? "" : (INPUT_ROLES[element.type] ?? "textbox");
  if (tag === "SELECT") return element.multiple || element.size > 1 ? "listbox" : "combobox";
  if (element.isContentEditable && !element.parentElement?.isContentEditable) return "textbox";
  return ROLES[tag] ?? "";
};
const NAMED_BY_TEXT = new Set(["button", "link", "heading", "option", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "checkbox", "radio", "switch", "treeitem", "columnheader", "cell", "gridcell"]);
/** A label's own words, without those of the field inside it. */
const labelText = (label) => {
  const copy = label.cloneNode(true);
  for (const field of copy.querySelectorAll("select,textarea,button")) field.remove();
  return copy.textContent;
};
const nameOf = (element, role) => {
  const byId = element.getAttribute("aria-labelledby");
  if (byId) {
    const text = byId.split(/\s+/).map((id) => element.getRootNode().getElementById?.(id)?.textContent).join(" ");
    if (squash(text)) return squash(text);
  }
  const label = element.getAttribute("aria-label");
  if (squash(label)) return squash(label);
  if (element.labels?.length) return squash([...element.labels].map(labelText).join(" "));
  if (element.tagName === "INPUT" && ["button", "submit", "reset"].includes(element.type)) return element.value || element.type;
  if (element.alt) return squash(element.alt);
  if (NAMED_BY_TEXT.has(role)) {
    const text = squash(element.innerText ?? element.textContent);
    if (text) return text;
    const image = element.querySelector("img[alt],svg title,[aria-label]");
    if (image) return squash(image.alt ?? image.getAttribute("aria-label") ?? image.textContent);
  }
  return squash(element.placeholder || element.title);
};
const refOf = (element) => {
  let ref = refs.byNode.get(element);
  if (!ref) {
    ref = `e${refs.next++}`;
    refs.byNode.set(element, ref);
  }
  refs.byRef.set(ref, new WeakRef(element));
  return ref;
};
const isSecret = (element) => element.type === "password" || /cc-|one-time-code/.test(element.autocomplete ?? "");

const outline = () => {
  const lines = [];
  refs.byRef.clear();
  let size = 0;
  const add = (depth, text) => {
    const line = `${"  ".repeat(depth)}- ${text}`;
    size += line.length + 1;
    lines.push(line);
  };
  const full = () => lines.length >= MAX_NODES || size >= MAX_TEXT;
  const walk = (node, depth) => {
    if (full()) return;
    if (node.nodeType === Node.TEXT_NODE) {
      const text = squash(node.data);
      if (text) add(depth, `text: ${text.slice(0, 300)}`);
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    if (/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD|LINK|META)$/.test(node.tagName) || node.getAttribute("aria-hidden") === "true" || !isShown(node)) {
      // A box without a size may still show what overflows it.
      const style = viewOf(node).getComputedStyle?.(node);
      if (!style || style.display === "none" || node.getAttribute("aria-hidden") === "true" || !node.children.length || /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD)$/.test(node.tagName)) return;
    }
    const role = roleOf(node);
    const clickable = !role && (node.hasAttribute("onclick") || (node.tabIndex >= 0 && node.hasAttribute("tabindex")) || (viewOf(node).getComputedStyle(node).cursor === "pointer" && node.parentElement && viewOf(node).getComputedStyle(node.parentElement).cursor !== "pointer"));
    let inner = depth;
    let named = false;
    if ((role && role !== "presentation" && role !== "none") || clickable) {
      const name = clickable ? squash(node.innerText).slice(0, 100) : nameOf(node, role).slice(0, 200);
      const marks = [];
      if (role === "heading") marks.push(`level=${node.getAttribute("aria-level") ?? node.tagName[1]}`);
      if (node.checked || node.getAttribute("aria-checked") === "true") marks.push("checked");
      if (node.disabled || node.getAttribute("aria-disabled") === "true") marks.push("disabled");
      if (node.getAttribute("aria-expanded")) marks.push(`expanded=${node.getAttribute("aria-expanded")}`);
      if (node.selected || node.getAttribute("aria-selected") === "true") marks.push("selected");
      if (node.getRootNode().activeElement === node) marks.push("focused");
      marks.push(`ref=${refOf(node)}`);
      let line = `${role || "clickable"}${name ? ` ${JSON.stringify(name)}` : ""} ${marks.map((mark) => `[${mark}]`).join(" ")}`;
      if (/^(textbox|searchbox|spinbutton|slider|combobox)$/.test(role) && node.value) {
        line += `: ${isSecret(node) ? "••••" : JSON.stringify((node.tagName === "SELECT" ? (node.selectedOptions[0]?.label ?? "") : node.value).slice(0, 200))}`;
      }
      if (role === "link") line += ` -> ${node.getAttribute("href").slice(0, 200)}`;
      add(depth, line);
      inner = depth + 1;
      named = NAMED_BY_TEXT.has(role) || clickable;
    }
    if (node.tagName === "SELECT") {
      for (const option of [...node.options].slice(0, 30)) add(inner, `option ${JSON.stringify(squash(option.label))}${option.selected ? " [selected]" : ""}`);
      return;
    }
    if (/^(SVG|TEXTAREA|INPUT)$/i.test(node.tagName)) return;
    if (node.tagName === "IFRAME") {
      if (node.contentDocument?.body) walk(node.contentDocument.body, inner);
      return;
    }
    const children = node.shadowRoot ? node.shadowRoot.childNodes : node.tagName === "SLOT" && node.assignedNodes().length ? node.assignedNodes() : node.childNodes;
    for (const child of children) {
      // The name already says its text; what else is inside it still counts.
      if (named && child.nodeType === Node.TEXT_NODE) continue;
      if (named && child.nodeType === Node.ELEMENT_NODE && !child.querySelector("a,button,input,select,textarea,[role]") && !roleOf(child)) continue;
      walk(child, inner);
    }
  };
  if (document.body) walk(document.body, 0);
  if (full()) lines.push("- … cut here; use `preview_evaluate` for the rest");
  return lines.join("\n");
};

// --- finding what is meant ------------------------------------------------------------------
const byRole = (rest) => {
  const [, role, , name, flag] = /^([\w-]+)(\[name=(["'].*["']|[^\]]+?)(\s+[is])?\])?$/.exec(rest)?.map((part) => part) ?? [];
  if (!role) throw new Error(`This locator is not understood: role=${rest}`);
  const wanted = name && name.replace(/^["']|["']$/g, "");
  return (element) => {
    if (roleOf(element) !== role) return false;
    if (!wanted) return true;
    const own = nameOf(element, role);
    return flag?.trim() === "s" ? own === wanted : own.toLowerCase().includes(wanted.toLowerCase());
  };
};
const findAll = (locator) => {
  const [, engine, rest] = /^(aria-ref|css|text|role|xpath|id|data-testid|placeholder|label)=([\s\S]*)$/.exec(locator) ?? [null, "css", locator];
  if (engine === "aria-ref") {
    const element = refs.byRef.get(rest)?.deref();
    if (!element?.isConnected) throw new Error(`The locator aria-ref=${rest} is gone: the page changed. Take a new preview_snapshot.`);
    return [element];
  }
  const every = (test) => everyRoot().flatMap((root) => [...root.querySelectorAll("*")].filter(test));
  if (engine === "text") {
    const exact = /^(["']).*\1$/.test(rest);
    const wanted = exact ? rest.slice(1, -1) : rest.toLowerCase();
    const says = (element) => !/^(SCRIPT|STYLE|HEAD|TITLE|HTML)$/.test(element.tagName) && (exact ? squash(element.textContent) === wanted : squash(element.textContent).toLowerCase().includes(wanted));
    // The innermost ones that say it.
    return every((element) => says(element) && ![...element.children].some(says));
  }
  if (engine === "role") return every(byRole(rest));
  if (engine === "label") return every((element) => element.labels?.length && nameOf(element, "").toLowerCase().includes(rest.toLowerCase()));
  if (engine === "xpath") {
    const result = document.evaluate(rest, document, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
    return Array.from({ length: result.snapshotLength }, (_, index) => result.snapshotItem(index));
  }
  const selector = { css: rest, id: `#${CSS.escape(rest)}`, "data-testid": `[data-testid=${JSON.stringify(rest)}]`, placeholder: `[placeholder*=${JSON.stringify(rest)} i]` }[engine];
  try {
    return everyRoot().flatMap((root) => [...root.querySelectorAll(selector)]);
  } catch {
    throw new Error(`This locator is not a valid selector: ${locator}`);
  }
};

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const deadline = Date.now() + (input.timeoutMs ?? 15000);
/** Tries until `attempt` gives something; its last complaint is the error. */
const until = async (attempt) => {
  for (;;) {
    const { value, wait } = attempt();
    if (value) return value;
    if (Date.now() >= deadline) throw new Error(wait);
    await pause(100);
  }
};
const describe = (element) => {
  const role = roleOf(element) || element.tagName.toLowerCase();
  const name = nameOf(element, role) || squash(element.textContent);
  return name ? `${role} "${name.slice(0, 60)}"` : role;
};
const wantedBy = (from) => from.locator ?? from.selector;
const one = (locator, { hidden = false } = {}) =>
  until(() => {
    const found = findAll(locator);
    const shown = hidden ? found : found.filter(isShown);
    if (!shown.length) return { wait: found.length ? `${locator} is on the page but hidden.` : `Nothing on the page matches the locator ${locator}.` };
    if (shown.length > 1) throw new Error(`The locator ${locator} matches ${shown.length} elements: ${shown.slice(0, 4).map(describe).join(", ")}. Use an aria-ref from preview_snapshot.`);
    return { value: shown[0] };
  });

/** The middle of what of `element` is on screen, in its own window's coordinates. */
const middle = (element) => {
  const view = viewOf(element);
  const rect = [...element.getClientRects()].find((one) => one.width > 0 && one.height > 0) ?? element.getBoundingClientRect();
  const left = Math.max(rect.left, 0);
  const top = Math.max(rect.top, 0);
  return { x: (left + Math.min(rect.right, view.innerWidth)) / 2, y: (top + Math.min(rect.bottom, view.innerHeight)) / 2 };
};
const deepest = (root, x, y) => {
  const hit = root.elementFromPoint(x, y);
  if (hit?.shadowRoot && hit.shadowRoot !== root) return deepest(hit.shadowRoot, x, y) ?? hit;
  if (hit?.contentDocument) {
    const rect = hit.getBoundingClientRect();
    return deepest(hit.contentDocument, x - rect.left - hit.clientLeft, y - rect.top - hit.clientTop) ?? hit;
  }
  return hit;
};
const contains = (outer, inner) => {
  for (let node = inner; node; node = node.parentNode ?? node.host) if (node === outer) return true;
  return false;
};

/** An element a pointer can reach, and where. */
const reach = async (locator) => {
  const element = await one(locator);
  return until(() => {
    if (!element.isConnected) throw new Error(`${locator} went away. Take a new preview_snapshot.`);
    if (element.matches(":disabled")) return { wait: `${describe(element)} is disabled.` };
    const { x, y } = middle(element);
    let hit = deepest(element.getRootNode(), x, y);
    if (!hit || !(contains(element, hit) || contains(hit, element))) {
      element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      const at = middle(element);
      hit = deepest(element.getRootNode(), at.x, at.y);
      const label = hit?.closest?.("label");
      if (hit && (contains(element, hit) || contains(hit, element) || label?.control === element)) return { value: { element: contains(element, hit) ? hit : element, ...at } };
      return { wait: `${describe(element)} is covered by ${hit ? describe(hit) : "nothing one can click"}.` };
    }
    return { value: { element: contains(element, hit) ? hit : element, x, y } };
  });
};
const target = async () => {
  const locator = wantedBy(input);
  if (locator) return reach(locator);
  const element = deepest(document, input.x, input.y);
  if (!element) throw new Error(`There is nothing at ${input.x}, ${input.y}; the viewport is ${innerWidth} × ${innerHeight}.`);
  return { element, x: input.x, y: input.y };
};

// --- pointer and keys -----------------------------------------------------------------------
const BUTTONS = { left: 0, middle: 1, right: 2 };
const point = (element, type, { x, y }, extra = {}) => {
  const view = viewOf(element);
  const quiet = /(enter|leave)$/.test(type);
  const init = { bubbles: !quiet, cancelable: !quiet, composed: true, view, clientX: x, clientY: y, screenX: x, screenY: y, ...extra };
  if (type.startsWith("pointer")) return element.dispatchEvent(new view.PointerEvent(type, { pointerId: 1, isPrimary: true, pointerType: "mouse", ...init }));
  return element.dispatchEvent(new view.MouseEvent(type, init));
};
const hover = (element, at) => {
  for (const type of ["pointerover", "pointerenter", "mouseover", "mouseenter", "pointermove", "mousemove"]) point(element, type, at);
};
const focusable = (element) => {
  for (let node = element; node; node = node.parentNode ?? node.host) {
    if (node.nodeType === Node.ELEMENT_NODE && (node.tabIndex >= 0 || node.isContentEditable) && !node.matches(":disabled")) return node;
  }
  return null;
};
const focused = (root = document) => {
  const element = root.activeElement;
  if (element?.shadowRoot?.activeElement) return focused(element.shadowRoot);
  if (element?.contentDocument) return focused(element.contentDocument);
  return element ?? document.body;
};
const isField = (element) => element.tagName === "TEXTAREA" || (element.tagName === "INPUT" && !["button", "submit", "reset", "checkbox", "radio", "file", "image", "color", "range"].includes(element.type));

const click = async (found, { button = "left", clickCount = 1 } = {}) => {
  const { element, x, y } = found;
  const file = element.closest?.("input[type=file]") ?? element.closest?.("label")?.control;
  if (file?.type === "file") throw new Error("This opens a file picker, which only the user can use. Set the files with action upload and this locator.");
  const at = { x, y };
  const code = BUTTONS[button];
  hover(element, at);
  for (let detail = 1; detail <= Math.min(3, Math.max(1, clickCount)); detail++) {
    const pressed = { button: code, buttons: [1, 4, 2][code], detail };
    const released = { button: code, buttons: 0, detail };
    const goes = point(element, "pointerdown", at, pressed);
    if (goes && point(element, "mousedown", at, pressed)) {
      const next = focusable(element);
      if (next) next.focus({ preventScroll: true });
      else focused()?.blur?.();
    }
    point(element, "pointerup", at, released);
    if (goes) point(element, "mouseup", at, released);
    if (!element.isConnected) return;
    if (button === "right") point(element, "contextmenu", at, pressed);
    else point(element, button === "left" ? "click" : "auxclick", at, released);
    if (button === "left" && detail === 2) point(element, "dblclick", at, released);
  }
};

const setValue = (element, value) => {
  const view = viewOf(element);
  const type = element.tagName === "TEXTAREA" ? view.HTMLTextAreaElement : element.tagName === "SELECT" ? view.HTMLSelectElement : view.HTMLInputElement;
  Object.getOwnPropertyDescriptor(type.prototype, "value").set.call(element, value);
  element.dispatchEvent(new view.InputEvent("input", { bubbles: true, composed: true, inputType: "insertReplacementText", data: value }));
};
const insert = (element, text) => {
  if (!text) return;
  const before = element.value;
  // As typing does: at the caret, with the page's own events and undo.
  if (element.ownerDocument.execCommand("insertText", false, text) && (before === undefined || element.value !== before)) return;
  if (before === undefined) throw new Error(`${describe(element)} takes no text.`);
  setValue(element, element.selectionStart === null ? before + text : before.slice(0, element.selectionStart) + text + before.slice(element.selectionEnd));
};
const type = async () => {
  const locator = wantedBy(input);
  let element = locator ? await one(locator) : focused();
  if (locator) {
    element = element.control ?? element;
    element.scrollIntoView({ block: "nearest", behavior: "instant" });
    element.focus({ preventScroll: true });
  }
  if (!isField(element) && !element.isContentEditable) throw new Error(locator ? `${describe(element)} is not a text field.` : "No text field has the focus. Give a locator, or click a field first.");
  if (element.disabled || element.readOnly) throw new Error(`${describe(element)} cannot be changed.`);
  const fixed = ["date", "time", "datetime-local", "month", "week", "number", "email"].includes(element.type);
  if (fixed) {
    setValue(element, input.clear ? input.text : element.value + input.text);
    if (input.text && !element.value) throw new Error(`${describe(element)} did not take "${input.text}"; a ${element.type} field needs its own format.`);
    element.dispatchEvent(new Event("change", { bubbles: true }));
    return null;
  }
  if (input.clear) {
    if (element.isContentEditable) viewOf(element).getSelection().selectAllChildren(element);
    else element.select();
    if (!input.text) element.ownerDocument.execCommand("delete");
  } else if (locator && !element.isContentEditable) {
    element.setSelectionRange?.(element.value.length, element.value.length);
  }
  insert(element, input.text);
  return null;
};

const KEY_CODES = { Enter: 13, Tab: 9, Escape: 27, Backspace: 8, Delete: 46, " ": 32, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, PageUp: 33, PageDown: 34, End: 35, Home: 36 };
const moveFocus = (from, back) => {
  const all = everyRoot().flatMap((root) => [...root.querySelectorAll("a[href],button,input,select,textarea,[tabindex],[contenteditable]")]).filter((element) => element.tabIndex >= 0 && !element.disabled && isShown(element));
  const index = all.indexOf(from);
  (all[(index + (back ? -1 : 1) + all.length) % all.length] ?? document.body).focus();
};
const scrollerOf = (element) => {
  for (let node = element; node; node = node.parentElement) {
    if (node.scrollHeight > node.clientHeight + 1 && /(auto|scroll|overlay)/.test(viewOf(node).getComputedStyle(node).overflowY)) return node;
  }
  return element.ownerDocument.scrollingElement;
};
const press = () => {
  const given = input.key === "Space" ? " " : input.key.length > 1 && /^[^+]+\+/.test(input.key) ? input.key.split("+").pop() : input.key;
  const held = new Set([...(input.modifiers ?? []), ...(input.key.length > 1 && input.key.includes("+") ? input.key.split("+").slice(0, -1) : [])]);
  const key = given.length === 1 && held.has("Shift") ? given.toUpperCase() : given;
  const element = focused();
  const view = viewOf(element);
  const code = /^[a-z]$/i.test(key) ? `Key${key.toUpperCase()}` : /^\d$/.test(key) ? `Digit${key}` : key === " " ? "Space" : key;
  const keyCode = KEY_CODES[key] ?? (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0);
  const init = { key, code, keyCode, which: keyCode, bubbles: true, cancelable: true, composed: true, view, altKey: held.has("Alt"), ctrlKey: held.has("Control"), metaKey: held.has("Meta"), shiftKey: held.has("Shift") };
  const goes = element.dispatchEvent(new view.KeyboardEvent("keydown", init));
  const plain = !held.has("Meta") && !held.has("Control") && !held.has("Alt");
  const prints = plain && (key.length === 1 || key === "Enter");
  if (goes && (!prints || element.dispatchEvent(new view.KeyboardEvent("keypress", init)))) {
    const field = isField(element) || element.isContentEditable;
    const run = (command, value) => element.ownerDocument.execCommand(command, false, value);
    if (!plain) {
      if (key.toLowerCase() === "a" && field) run("selectAll");
    } else if (key === "Tab") moveFocus(element, held.has("Shift"));
    else if (key === "Enter") {
      if (element.isContentEditable) run(held.has("Shift") ? "insertLineBreak" : "insertParagraph");
      else if (element.tagName === "TEXTAREA") insert(element, "\n");
      else if (element.matches("a[href],button,summary")) element.click();
      else if (element.form) {
        const submit = [...element.form.elements].find((one) => one.type === "submit" || one.type === "image");
        element.dispatchEvent(new view.Event("change", { bubbles: true }));
        if (submit) submit.click();
        else element.form.requestSubmit();
      }
    } else if (field && key === "Backspace") run("delete");
    else if (field && key === "Delete") run("forwardDelete");
    else if (field && key.length === 1) insert(element, key);
    else if (field && /^(Arrow|Home|End)/.test(key)) {
      const [direction, unit] = { ArrowLeft: ["left", "character"], ArrowRight: ["right", "character"], ArrowUp: ["backward", "line"], ArrowDown: ["forward", "line"], Home: ["backward", "lineboundary"], End: ["forward", "lineboundary"] }[key];
      view.getSelection().modify(held.has("Shift") ? "extend" : "move", direction, unit);
    } else if (key === " " && element.matches("button,summary,input[type=checkbox],input[type=radio],input[type=button],input[type=submit]")) element.click();
    else if (key === "Escape") document.querySelector("dialog[open]:modal")?.requestClose?.();
    else {
      const scroller = scrollerOf(element);
      const page = scroller.clientHeight * 0.9;
      const by = { ArrowUp: -40, ArrowDown: 40, PageUp: -page, PageDown: page, " ": page, Home: -scroller.scrollHeight, End: scroller.scrollHeight }[key];
      if (by) scroller.scrollBy({ top: by, behavior: "instant" });
    }
  }
  const after = element.isConnected ? element : focused();
  after.dispatchEvent(new view.KeyboardEvent("keyup", init));
  return null;
};

const drag = async () => {
  const source = await reach(input.source);
  hover(source.element, source);
  const held = { button: 0, buttons: 1 };
  point(source.element, "pointerdown", source, held);
  point(source.element, "mousedown", source, held);
  const moved = source.element.closest("[draggable=true]");
  const view = viewOf(source.element);
  const data = new view.DataTransfer();
  const carry = (element, type, at) => element.dispatchEvent(new view.DragEvent(type, { bubbles: true, cancelable: true, composed: true, view, clientX: at.x, clientY: at.y, dataTransfer: data }));
  const native = moved && carry(moved, "dragstart", source);
  const end = await one(input.target);
  end.scrollIntoView({ block: "nearest", behavior: "instant" });
  const at = middle(end);
  const under = () => deepest(document, at.x, at.y) ?? end;
  // Libraries want to see the way there, not only its end.
  for (let step = 1; step <= 8; step++) {
    const way = { x: source.x + ((at.x - source.x) * step) / 8, y: source.y + ((at.y - source.y) * step) / 8 };
    const over = deepest(document, way.x, way.y) ?? document.body;
    if (native) carry(over, "dragover", way);
    else {
      point(over, "pointermove", way, held);
      point(over, "mousemove", way, held);
    }
    await pause(16);
  }
  if (native) {
    carry(under(), "dragenter", at);
    const taken = !carry(under(), "dragover", at);
    if (taken) carry(under(), "drop", at);
    carry(moved, "dragend", at);
    if (!taken) throw new Error(`${describe(end)} did not take the drop.`);
  } else {
    point(under(), "pointerup", at, { button: 0 });
    point(under(), "mouseup", at, { button: 0 });
  }
  return null;
};

const upload = async () => {
  const locator = wantedBy(input) ?? "input[type=file]";
  let element = await one(locator, { hidden: true });
  element = element.control ?? element;
  if (element.type !== "file") throw new Error(`${describe(element)} is not a file input. Give the locator of the <input type=file>.`);
  if (input.files.length > 1 && !element.multiple) throw new Error("This input takes one file.");
  const view = viewOf(element);
  const data = new view.DataTransfer();
  for (const file of input.files) {
    data.items.add(new view.File([Uint8Array.from(atob(file.data), (char) => char.charCodeAt(0))], file.name, { type: file.type }));
  }
  element.files = data.files;
  element.dispatchEvent(new view.Event("input", { bubbles: true, composed: true }));
  element.dispatchEvent(new view.Event("change", { bubbles: true }));
  return { files: [...element.files].map((file) => file.name) };
};

const select = async () => {
  const element = await one(wantedBy(input));
  if (element.tagName !== "SELECT") throw new Error(`${describe(element)} is not a native select. Click it open, then click the option.`);
  if (input.values.length > 1 && !element.multiple) throw new Error("This select takes one value.");
  const wanted = input.values.map((value) => {
    const option = [...element.options].find((one) => one.value === value) ?? [...element.options].find((one) => squash(one.label) === squash(value));
    if (!option) throw new Error(`There is no option "${value}". Options: ${[...element.options].slice(0, 20).map((one) => one.label).join(", ")}.`);
    return option;
  });
  element.focus({ preventScroll: true });
  if (element.multiple) for (const option of element.options) option.selected = wanted.includes(option);
  else element.selectedIndex = wanted.length ? wanted[0].index : -1;
  element.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
  return { selected: [...element.selectedOptions].map((option) => option.value) };
};

const scroll = async () => {
  const locator = wantedBy(input);
  const from = locator ? await one(locator) : (deepest(document, innerWidth / 2, innerHeight / 2) ?? document.body);
  const own = locator && (from.scrollHeight > from.clientHeight || from.scrollWidth > from.clientWidth);
  const scroller = own ? from : scrollerOf(from);
  const { scrollLeft, scrollTop } = scroller;
  scroller.scrollBy({ left: input.deltaX ?? 0, top: input.deltaY ?? 0, behavior: "instant" });
  return { moved: { x: scroller.scrollLeft - scrollLeft, y: scroller.scrollTop - scrollTop }, atEnd: scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1 };
};

const requests = () =>
  performance
    .getEntriesByType("resource")
    .filter((entry) => ["fetch", "xmlhttprequest"].includes(entry.initiatorType) || entry.responseStatus >= 400)
    .slice(-30)
    .map((entry) => ({ url: entry.name.slice(0, 500), kind: entry.initiatorType, status: entry.responseStatus || null, failed: entry.responseStatus >= 400, timestamp: new Date(performance.timeOrigin + entry.startTime).toISOString() }));

switch (operation) {
  case "ready":
    return document.readyState !== "loading";
  case "snapshot": {
    const text = document.body?.innerText ?? "";
    return { visibleText: text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT)}…` : text, accessibilityTree: outline(), networkEntries: requests() };
  }
  case "matches": {
    const locator = wantedBy(input);
    if (locator && !findAll(locator).some(isShown)) return false;
    if (input.urlIncludes && !location.href.includes(input.urlIncludes)) return false;
    return !input.text || documentsIn(document).some((one) => one.body?.innerText.includes(input.text));
  }
  case "click":
    await click(await target(), input);
    return null;
  case "hover": {
    const found = await target();
    hover(found.element, found);
    return null;
  }
  case "type":
    return type();
  case "press":
    return press();
  case "select":
    return select();
  case "drag":
    return drag();
  case "upload":
    return upload();
  case "scroll":
    return scroll();
  default:
    throw new Error(`There is no operation ${operation}.`);
}
