import type { DesktopAccountDevice } from "@zerux/contracts/ipc";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import * as Schema from "effect/Schema";
import { getMessages } from "gt-react";
import { useSyncExternalStore } from "react";
import { environmentCatalog } from "~/connection/catalog";
import { connectPairing } from "~/connection/onboarding";
import {
  readLocalStorageValue,
  useLocalStorage,
  writeLocalStorageValue,
} from "~/hooks/useLocalStorage";
import { makeVerificationCode } from "~/lib/verificationCode";
import { useAtomCommand } from "~/state/use-atom-command";
import { ownDevice, readAccount } from "./account";

const RECORD_KEY = "zerux:connect-computers:v1";
const ConnectRecord = Schema.Struct({
  email: Schema.NullOr(Schema.String),
  /** Environments this window got through the account. */
  added: Schema.Array(Schema.String),
  /** Environments the user took out of this window, which stay out until added again. */
  removed: Schema.Array(Schema.String),
});
type ConnectRecord = typeof ConnectRecord.Type;
export const EMPTY_RECORD: ConnectRecord = { email: null, added: [], removed: [] };

export const readConnectRecord = () =>
  readLocalStorageValue(RECORD_KEY, EMPTY_RECORD, ConnectRecord);
export const writeConnectRecord = (update: (record: ConnectRecord) => ConnectRecord) =>
  writeLocalStorageValue(RECORD_KEY, update, EMPTY_RECORD, ConnectRecord);
export const useConnectRecord = () => useLocalStorage(RECORD_KEY, EMPTY_RECORD, ConnectRecord)[0];

const without = (ids: ReadonlyArray<string>, id: string) => ids.filter((one) => one !== id);

/** Keeps a computer the user took out of this window from coming back by itself. */
export function keepOut(environmentId: EnvironmentId): void {
  writeConnectRecord((record) => ({
    ...record,
    added: without(record.added, environmentId),
    removed: [...without(record.removed, environmentId), environmentId],
  }));
}

export type ConnectAttempt =
  /** `code`: the number to compare while the user of the other computer has to approve. */
  | { readonly phase: "connecting"; readonly code: string | null }
  | { readonly phase: "failed"; readonly problem: string };

let attempts: ReadonlyMap<string, ConnectAttempt> = new Map();
const listeners = new Set<() => void>();

export function setAttempt(deviceId: string, attempt: ConnectAttempt | null): void {
  if (attempt === null && !attempts.has(deviceId)) return;
  const next = new Map(attempts);
  if (attempt) next.set(deviceId, attempt);
  else next.delete(deviceId);
  attempts = next;
  for (const listener of listeners) listener();
}

export const useConnectAttempts = () =>
  useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => attempts,
  );

/** Adds a computer of the account to this window; `saved`: what the window has of it already. */
export function useConnectComputer() {
  const pair = useAtomCommand(connectPairing, { reportFailure: false });
  const remove = useAtomCommand(environmentCatalog.remove, { reportFailure: false });
  return async (device: DesktopAccountDevice, saved: EnvironmentId | null): Promise<void> => {
    const account = window.desktopBridge?.account;
    const signedIn = readAccount();
    if (!account || !signedIn?.email || attempts.get(device.id)?.phase === "connecting") return;
    setAttempt(device.id, { phase: "connecting", code: null });
    try {
      const { url, code, approval } = await account.connect(device.id);
      const verificationCode = makeVerificationCode();
      if (approval) setAttempt(device.id, { phase: "connecting", code: verificationCode });
      // What was saved of it no longer works.
      if (saved) await remove(saved);
      const ownName = ownDevice(signedIn)?.name;
      const result = await pair({
        host: url,
        pairingCode: code,
        verificationCode,
        ...(ownName ? { clientLabel: ownName } : {}),
      });
      if (result._tag === "Success") {
        writeConnectRecord((record) => ({
          email: signedIn.email,
          added: [...without(record.added, device.environmentId), device.environmentId],
          removed: without(record.removed, device.environmentId),
        }));
      } else if (!isAtomCommandInterrupted(result)) {
        const problem = atomCommandFailureMessage(result, await getMessages());
        setAttempt(device.id, { phase: "failed", problem });
        return;
      }
      setAttempt(device.id, null);
    } catch (error) {
      const problem = thrownErrorMessage(error, await getMessages()) ?? String(error);
      setAttempt(device.id, { phase: "failed", problem });
    }
  };
}
