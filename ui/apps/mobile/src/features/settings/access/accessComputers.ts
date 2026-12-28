import { useAtomValue } from "@effect/atom-react";
import type { AccessComputer } from "@zerux/client-runtime/access-clients";
import {
  type AtomCommandResult,
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import { resolveEnvironmentMachineKind } from "@zerux/contracts/server";
import * as Atom from "effect/reactivity/Atom";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import { getMessages } from "gt-react-native";

import * as Dialog from "../../../components/ui/Dialog";
import { authEnvironment } from "../../../state/auth";
import { environmentPresentations } from "../../../state/presentation";
import { projectEnvironmentPresentation } from "../../../state/environments";

/** The connected environments, with everything each lets in. */
const accessComputersAtom = Atom.make((get): ReadonlyArray<AccessComputer> => {
  const computers: AccessComputer[] = [];
  for (const [environmentId, presentation] of get(environmentPresentations.presentationsAtom)) {
    if (presentation.connection.phase !== "connected") continue;
    const { displayUrl, label, serverConfig } = projectEnvironmentPresentation(
      environmentId,
      presentation,
    );
    const event = AsyncResult.getOrElse(
      get(authEnvironment.accessChanges({ environmentId, input: null })),
      () => null,
    );
    computers.push({
      environmentId,
      label,
      machine: resolveEnvironmentMachineKind(serverConfig),
      address: displayUrl,
      approvalRequired: serverConfig?.settings.requireConnectDeviceApproval ?? false,
      access: event?.type === "snapshot" ? event.payload : null,
    });
  }
  return computers;
}).pipe(Atom.withLabel("mobile:access-computers"));

export const useAccessComputers = () => useAtomValue(accessComputersAtom);

/** The codes made on this phone by link id. The environment never shows a code again. */
export const createdPairingCodesAtom = Atom.make<ReadonlyMap<string, string>>(new Map()).pipe(
  Atom.keepAlive,
  Atom.withLabel("mobile:created-pairing-codes"),
);

/** Tells why a command failed, and whether it went through. */
export async function reportAccessFailure(
  title: string,
  result: AtomCommandResult<unknown, unknown>,
): Promise<boolean> {
  if (result._tag === "Success") return true;
  if (!isAtomCommandInterrupted(result)) {
    Dialog.alert(title, atomCommandFailureMessage(result, await getMessages()));
  }
  return false;
}
