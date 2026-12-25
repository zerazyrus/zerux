/**
 * Browsers match `:focus-visible` after any key press, so Esc would draw a ring on whatever a
 * closed dialog hands focus to, or on a control focused with the mouse. The root element carries
 * this attribute until the keyboard moves focus; the `focus-visible` variant in index.css and
 * `hasKeyboardFocus` ignore focus meanwhile. Text fields always show theirs.
 */
const QUIET_ATTRIBUTE = "data-quiet-focus";

const NAVIGATION_KEYS = new Set([
  "Tab",
  "F6",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Home",
  "End",
  "PageUp",
  "PageDown",
]);

/** `:focus-visible`, for focus the user moved with the keyboard, and for any text field. */
export function hasKeyboardFocus(element: Element): boolean {
  return (
    element.matches(":focus-visible") &&
    (element.matches(":read-write") ||
      !element.ownerDocument.documentElement.hasAttribute(QUIET_ATTRIBUTE))
  );
}

/** Shows focus from now on: a command moved it for the keyboard. */
export function showKeyboardFocus(doc: Document) {
  doc.documentElement.removeAttribute(QUIET_ATTRIBUTE);
}

/** Follows whether focus moves by keyboard or pointer in one window's document. */
export function trackKeyboardFocus(doc: Document): () => void {
  const root = doc.documentElement;
  let navigating = false;
  const onKeyDown = (event: KeyboardEvent) => {
    navigating =
      NAVIGATION_KEYS.has(event.key) && !event.metaKey && !event.ctrlKey && !event.altKey;
  };
  // The key alone is not enough: arrows also move the caret and scroll.
  const onFocusIn = () => {
    if (navigating) showKeyboardFocus(doc);
  };
  const onPointerDown = () => {
    navigating = false;
    root.setAttribute(QUIET_ATTRIBUTE, "");
  };
  root.setAttribute(QUIET_ATTRIBUTE, "");
  doc.addEventListener("keydown", onKeyDown, true);
  doc.addEventListener("focusin", onFocusIn, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  return () => {
    showKeyboardFocus(doc);
    doc.removeEventListener("keydown", onKeyDown, true);
    doc.removeEventListener("focusin", onFocusIn, true);
    doc.removeEventListener("pointerdown", onPointerDown, true);
  };
}
