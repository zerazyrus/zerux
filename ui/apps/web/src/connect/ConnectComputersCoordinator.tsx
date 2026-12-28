import { useEffect, useRef } from "react";

import { environmentCatalog } from "~/connection/catalog";
import { useEnvironments } from "~/state/environments";
import { useAtomCommand } from "~/state/use-atom-command";
import { isPhone, isSignedIn, useAccount } from "./account";
import {
  EMPTY_RECORD,
  setAttempt,
  useConnectComputer,
  useConnectRecord,
  writeConnectRecord,
} from "./computers";

/** Keeps the computers of the user's account in this window, and takes them out on sign-out. */
export function ConnectComputersCoordinator() {
  const account = useAccount();
  const record = useConnectRecord();
  const { environments, isReady } = useEnvironments();
  const connect = useConnectComputer();
  const remove = useAtomCommand(environmentCatalog.remove, { reportFailure: false });
  /** Tried since it came online: one that refuses is not asked over and over. */
  const tried = useRef(new Set<string>());

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- brings the saved connections in line with the account, which the desktop shell pushes
  useEffect(() => {
    if (account === null || !isReady) return;
    const saved = new Map(environments.map((one) => [one.environmentId as string, one]));
    const forget = (ids: ReadonlyArray<string>) => {
      for (const id of ids) {
        const environment = saved.get(id);
        if (environment) void remove(environment.environmentId);
      }
    };
    const connected = account.status === "connected" && account.email !== null;
    if (
      record.email !== null &&
      (connected ? account.email !== record.email : !isSignedIn(account))
    ) {
      forget(record.added);
      tried.current.clear();
      writeConnectRecord(() => EMPTY_RECORD);
      return;
    }
    if (!connected) return;

    const known = new Set(account.devices.map((device) => device.environmentId));
    const gone = record.added.filter((id) => !known.has(id));
    if (gone.length > 0) {
      forget(gone);
      writeConnectRecord((current) => ({
        ...current,
        added: current.added.filter((id) => known.has(id)),
      }));
    }
    for (const device of account.devices) {
      if (device.id === account.own || isPhone(device)) continue;
      const environment = saved.get(device.environmentId);
      const phase = environment?.connection.phase;
      if (!device.online || !device.url || phase === "connected") {
        tried.current.delete(device.id);
        setAttempt(device.id, null);
        continue;
      }
      if (record.removed.includes(device.environmentId) || tried.current.has(device.id)) continue;
      if (environment && (phase !== "error" || !environment.entry.enabled)) continue;
      tried.current.add(device.id);
      void connect(device, environment?.environmentId ?? null);
    }
  }, [account, connect, environments, isReady, record, remove]);

  return null;
}
