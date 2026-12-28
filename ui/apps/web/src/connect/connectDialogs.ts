import { useSyncExternalStore } from "react";

export type AccountPage = "profile" | "connect" | "mobile";
type OpenDialog =
  | { readonly kind: "sign-in" }
  | { readonly kind: "account"; readonly page: AccountPage };

let open: OpenDialog | null = null;
const listeners = new Set<() => void>();

function show(next: OpenDialog | null): void {
  open = next;
  for (const listener of listeners) listener();
}

export const openSignIn = () => show({ kind: "sign-in" });
export const openAccount = (page: AccountPage = "profile") => show({ kind: "account", page });
export const closeConnectDialog = () => show(null);
export const useConnectDialog = () =>
  useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => open,
  );
