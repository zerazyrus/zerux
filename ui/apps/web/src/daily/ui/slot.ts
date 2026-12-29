import type { ReactElement, ReactNode } from "react";

/** Draws a Base UI part as its only child when `asChild` is set, else around its children. */
export function slot(asChild: boolean | undefined, children: ReactNode) {
  return asChild ? { render: children as ReactElement } : { children };
}

/** `slot` for a part that is a button, unless the child is another element. */
export function buttonSlot(asChild: boolean | undefined, children: ReactNode) {
  if (!asChild) return { children };
  const render = children as ReactElement;
  return { render, nativeButton: typeof render.type !== "string" || render.type === "button" };
}
