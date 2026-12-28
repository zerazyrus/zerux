import type { PreviewForwardedShortcut } from "@zerux/contracts/keybindings";
import { matchesKeybindingShortcut } from "@zerux/shared/keybindingMatching";
import { ipcRenderer } from "./ipc.ts";

import "./PickPreload.ts";

// --- app shortcuts pressed in the page ------------------------------------------------------
// A page may take these for itself (its own ⌘F, a map's zoom); every other one is the app's.
const PAGE_FIRST = new Set<string>([
  "preview.find",
  "preview.zoomIn",
  "preview.zoomOut",
  "preview.resetZoom",
]);
let shortcuts: ReadonlyArray<PreviewForwardedShortcut> = [];
ipcRenderer.on("zerux:shortcuts", (_event, next: ReadonlyArray<PreviewForwardedShortcut>) => {
  shortcuts = next;
});

const commandFor = (event: KeyboardEvent): string | undefined => {
  if (!event.isTrusted || event.isComposing) return undefined;
  if (event.code === "KeyR" && event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey)
    return "reload";
  return shortcuts.find(({ shortcut }) => matchesKeybindingShortcut(event, shortcut, "MacIntel"))
    ?.command;
};
const take = (event: KeyboardEvent, command: string): void => {
  event.preventDefault();
  event.stopImmediatePropagation();
  if (!event.repeat) ipcRenderer.send("zerux:command", command);
};
window.addEventListener(
  "keydown",
  (event) => {
    const command = commandFor(event);
    if (command !== undefined && !PAGE_FIRST.has(command)) take(event, command);
  },
  true,
);
window.addEventListener("keydown", (event) => {
  const command = event.defaultPrevented ? undefined : commandFor(event);
  if (command !== undefined && PAGE_FIRST.has(command)) take(event, command);
});

// --- the tab's icon -------------------------------------------------------------------------
window.addEventListener("load", () => {
  if (!/^https?:$/u.test(location.protocol)) return;
  const icons = [...document.querySelectorAll<HTMLLinkElement>('link[rel~="icon" i]')];
  const urls = icons.map((icon) => icon.href).filter((href) => /^(https?|data):/u.test(href));
  ipcRenderer.send("zerux:icons", [
    ...urls.slice(0, 8),
    new URL("/favicon.ico", location.href).href,
  ]);
});

ipcRenderer.send("zerux:ready");
