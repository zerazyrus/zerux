import type { DesktopBridge } from "@zerux/contracts";

// Preload installs desktopBridge before web code runs, so module-load detection is reliable.
export const isElectron = typeof window !== "undefined" && window.desktopBridge !== undefined;

/** Whether the desktop shell has this capability; false in a browser. */
export const hasDesktop = (name: keyof DesktopBridge): boolean =>
  typeof window !== "undefined" && window.desktopBridge?.[name] !== undefined;
