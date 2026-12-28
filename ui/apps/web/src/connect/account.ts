import type {
  DesktopAccountDevice,
  DesktopAccountState,
  DesktopBridge,
} from "@zerux/contracts/ipc";
import { useSyncExternalStore } from "react";

export type AccountBridge = NonNullable<DesktopBridge["account"]>;

/** The computers and phones of the user's account, as the desktop shell last told. */
let current: DesktopAccountState | null = null;
let following = false;
const listeners = new Set<() => void>();

export function publishAccount(next: DesktopAccountState): void {
  current = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  const account = window.desktopBridge?.account;
  if (account && !following) {
    following = true;
    account.onState(publishAccount);
    void account.getState().then(publishAccount);
  }
  return () => listeners.delete(listener);
}

export const readAccount = () => current;

/** Null in a browser, on the phone, and until the desktop shell has answered. */
export function useAccount(): DesktopAccountState | null {
  return useSyncExternalStore(subscribe, readAccount);
}

/** Signed in, also while the account server cannot be reached. */
export const isSignedIn = (account: DesktopAccountState | null) =>
  account?.status === "connected" || account?.status === "connecting";

/** Phones use the computers and are not used themselves. */
export const isPhone = (device: DesktopAccountDevice) => device.os.startsWith("iOS");

export const ownDevice = (account: DesktopAccountState | null) =>
  account?.devices.find((device) => device.id === account.own);

export async function signOut(): Promise<void> {
  const next = await window.desktopBridge?.account?.signOut();
  if (next) publishAccount(next);
}
