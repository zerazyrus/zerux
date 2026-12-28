import type { DesktopBridge } from "@zerux/contracts/ipc";

type PhoneWindow = {
  readonly webkit?: {
    readonly messageHandlers?: {
      readonly zerux?: { readonly postMessage: (message: string) => void };
    };
  };
};

// Preload installs desktopBridge before web code runs, so module-load detection is reliable.
export const isElectron = typeof window !== "undefined" && window.desktopBridge !== undefined;

/** Leaves this computer for the list of the others; only the phone app has one. */
export const chooseComputer: (() => void) | undefined = (() => {
  if (typeof window === "undefined") return undefined;
  const shell = (window as PhoneWindow).webkit?.messageHandlers?.zerux;
  return shell && (() => shell.postMessage("computers"));
})();

/** Whether the desktop shell has this capability; false in a browser. */
export const hasDesktop = (name: keyof DesktopBridge): boolean =>
  typeof window !== "undefined" && window.desktopBridge?.[name] !== undefined;
