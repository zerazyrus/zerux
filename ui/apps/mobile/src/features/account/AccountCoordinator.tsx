import { useAtomValue } from "@effect/atom-react";
import { useEffect, useRef } from "react";

import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { accountRecordAtom, forgetAdded, useAccount } from "./account";
import { connectComputer, isPhone, removeEnvironment, setAttempt } from "./computers";

/** Keeps the computers of the user's account on this phone, and takes them out on sign-out. */
export function AccountCoordinator() {
  const account = useAccount();
  const record = useAtomValue(accountRecordAtom);
  const { isLoadingSavedConnection } = useSavedRemoteConnections();
  const environments = useWorkspaceEnvironments();
  /** Tried since it came online: one that refuses is not asked over and over. */
  const tried = useRef(new Set<string>());

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- brings the saved connections in line with the account, which the account server tells
  useEffect(() => {
    if (!account.isLoaded || isLoadingSavedConnection) return;
    const saved = new Map(environments.map((one) => [one.environmentId as string, one]));
    const drop = (ids: ReadonlyArray<string>) => {
      if (ids.length === 0) return;
      for (const id of ids) {
        const environment = saved.get(id);
        if (environment) void removeEnvironment(environment.environmentId);
      }
      forgetAdded(ids);
    };
    if (!account.isSignedIn) {
      tried.current.clear();
      drop(record.added);
      return;
    }
    // Before the first answer nobody knows what is gone.
    if (account.devices === null) return;
    const known = new Set(account.devices.map((device) => device.environmentId));
    drop(record.added.filter((id) => !known.has(id)));
    for (const device of account.devices) {
      if (device.id === account.own || isPhone(device)) continue;
      const environment = saved.get(device.environmentId);
      const state = environment?.connectionState;
      if (!device.online || !device.url || state === "connected") {
        tried.current.delete(device.id);
        setAttempt(device.id, null);
        continue;
      }
      if (record.removed.includes(device.environmentId) || tried.current.has(device.id)) continue;
      if (environment && (state !== "error" || !environment.isEnabled)) continue;
      tried.current.add(device.id);
      void connectComputer(device, environment?.environmentId ?? null);
    }
  }, [account, environments, isLoadingSavedConnection, record]);

  return null;
}
