import { useAtomValue } from "@effect/atom-react";
import * as Atom from "effect/reactivity/Atom";
import { EnvironmentId } from "@zerux/contracts/baseSchemas";
import * as Crypto from "expo-crypto";

import { environmentCatalog } from "../../connection/catalog";
import { appAtomRegistry } from "../../state/atom-registry";
import { pairEnvironment } from "../../state/use-remote-environment-registry";
import { runAtomCommand } from "@zerux/client-runtime/state/runtime";
import { recordAdded, wayInto, type AccountDevice } from "./account";

export type ConnectAttempt =
  /** `code`: the number to compare while the user of the computer has to approve. */
  | { readonly phase: "connecting"; readonly code: string | null }
  | { readonly phase: "failed"; readonly problem: string | null };

const attemptsAtom = Atom.make<ReadonlyMap<string, ConnectAttempt>>(new Map()).pipe(
  Atom.keepAlive,
  Atom.withLabel("mobile:account-connect-attempts"),
);

export const useConnectAttempts = () => useAtomValue(attemptsAtom);

export function setAttempt(deviceId: string, attempt: ConnectAttempt | null): void {
  const attempts = appAtomRegistry.get(attemptsAtom);
  if (attempt === null && !attempts.has(deviceId)) return;
  const next = new Map(attempts);
  if (attempt) next.set(deviceId, attempt);
  else next.delete(deviceId);
  appAtomRegistry.set(attemptsAtom, next);
}

/** Phones use the computers and are not used themselves. */
export const isPhone = (device: AccountDevice) => device.os.startsWith("iOS");

/** Four digits to compare on both screens, so nobody else is approved in this phone's place. */
function makeVerificationCode(): string {
  return String(1000 + (Crypto.getRandomValues(new Uint32Array(1))[0]! % 9000));
}

export const removeEnvironment = (environmentId: EnvironmentId) =>
  runAtomCommand(appAtomRegistry, environmentCatalog.remove, environmentId, {
    reportFailure: false,
  });

/** Adds a computer of the account to this phone; `saved`: what the phone has of it already. */
export async function connectComputer(
  device: AccountDevice,
  saved: EnvironmentId | null,
): Promise<void> {
  if (appAtomRegistry.get(attemptsAtom).get(device.id)?.phase === "connecting") return;
  setAttempt(device.id, { phase: "connecting", code: null });
  try {
    const { url, code, approval } = await wayInto(device);
    const verificationCode = makeVerificationCode();
    if (approval) setAttempt(device.id, { phase: "connecting", code: verificationCode });
    // What was saved of it no longer works.
    if (saved) await removeEnvironment(saved);
    const outcome = await pairEnvironment(
      `${url.replace(/\/+$/, "")}/pair#token=${encodeURIComponent(code)}`,
      EnvironmentId.make(device.environmentId),
      verificationCode,
    );
    if (outcome.ok) recordAdded(device.environmentId);
    setAttempt(device.id, outcome.ok ? null : { phase: "failed", problem: outcome.error });
  } catch (error) {
    setAttempt(device.id, {
      phase: "failed",
      problem: error instanceof Error ? error.message : String(error),
    });
  }
}
