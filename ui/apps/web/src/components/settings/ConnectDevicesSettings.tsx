import type { AuthConnectDevice, AuthPairingLink, EnvironmentId } from "@zerux/contracts";
import {
  type AtomCommandResult,
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import * as DateTime from "effect/DateTime";
import { getMessages, T, useGT, useMessages, Var } from "gt-react";
import { useState } from "react";

import { deviceName, describeDevice } from "~/connect/deviceText";
import { useClientSettings } from "~/hooks/useSettings";
import { authEnvironment } from "~/state/auth";
import { useAtomCommand } from "~/state/use-atom-command";
import { formatDateTimeTimestamp } from "~/timestampFormat";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "./itemRows";
import { SettingsSection } from "./settingsLayout";

export async function reportAccessFailure(
  title: string,
  result: AtomCommandResult<unknown, unknown>,
): Promise<void> {
  if (result._tag === "Success" || isAtomCommandInterrupted(result)) return;
  toastManager.add({
    type: "error",
    title,
    description: atomCommandFailureMessage(result, await getMessages()),
  });
}

/** A device that has to be let in here before it can connect. */
export function WaitingDeviceRow({
  environmentId,
  link,
}: {
  readonly environmentId: EnvironmentId;
  readonly link: AuthPairingLink;
}) {
  const gt = useGT();
  const m = useMessages();
  const approve = useAtomCommand(authEnvironment.approveDevice, { reportFailure: false });
  const deny = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const request = link.connectDeviceRequest;
  if (!request) return null;

  const answer = async (allow: boolean) => {
    setBusy(true);
    if (allow) {
      const result = await approve({ environmentId, input: { pairingLinkId: link.id } });
      await reportAccessFailure(gt`Could not approve the device`, result);
    } else {
      const result = await deny({ environmentId, input: { id: link.id } });
      await reportAccessFailure(gt`Could not deny the device`, result);
    }
    setBusy(false);
  };

  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className={ITEM_ROW_INNER_CLASSNAME}>
        <div className="min-w-0 flex-1 space-y-1">
          <p className="text-sm font-medium text-foreground">
            <T>
              Waiting for approval ·{" "}
              <span className="font-mono tabular-nums">
                <Var>{request.verificationCode}</Var>
              </span>
            </T>
          </p>
          <p className="text-xs text-muted-foreground">
            <T>
              <Var>{describeDevice(request.client, m)}</Var>. Approve only if the device in front of
              you shows this code.
            </T>
          </p>
        </div>
        <div className="flex w-full shrink-0 items-center gap-2 sm:w-auto sm:justify-end">
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={busy}
            onClick={() => void answer(false)}
          >
            <T>Deny</T>
          </Button>
          <Button size="xs" disabled={busy} onClick={() => void answer(true)}>
            {busy ? gt`Saving…` : gt`Approve`}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function ConnectDevicesSettings({
  environmentId,
  requests,
  devices,
  requestRevoke,
}: {
  readonly environmentId: EnvironmentId;
  readonly requests: ReadonlyArray<AuthPairingLink>;
  readonly devices: ReadonlyArray<AuthConnectDevice>;
  /** Revokes now, or first asks to turn approval on when it is off. */
  readonly requestRevoke: (title: string, revoke: () => Promise<void>) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);
  const revoke = useAtomCommand(authEnvironment.revokeConnectDevice, { reportFailure: false });
  const [revoking, setRevoking] = useState<string | null>(null);

  const revokeDevice = async (proofKeyThumbprint: string) => {
    setRevoking(proofKeyThumbprint);
    const result = await revoke({ environmentId, input: { proofKeyThumbprint } });
    setRevoking(null);
    await reportAccessFailure(gt`Could not revoke the device`, result);
  };

  return (
    <SettingsSection id="connect-devices" title={gt`Zerux Connect devices`}>
      {requests.map((link) => (
        <WaitingDeviceRow key={link.id} environmentId={environmentId} link={link} />
      ))}
      {devices.map((device) => {
        const busy = revoking === device.proofKeyThumbprint;
        const since = formatDateTimeTimestamp(
          DateTime.formatIso(device.approvedAt),
          timestampFormat,
        );
        return (
          <div key={device.proofKeyThumbprint} className={ITEM_ROW_CLASSNAME}>
            <div className={ITEM_ROW_INNER_CLASSNAME}>
              <div className="min-w-0 flex-1 space-y-1">
                <p className="text-sm font-medium text-foreground">
                  {describeDevice(device.client, m)}
                </p>
                <p className="text-xs text-muted-foreground">
                  <span className="font-mono tabular-nums">{device.verificationCode}</span>
                  <span aria-hidden> · </span>
                  <T>
                    Trusted since <Var>{since}</Var>
                  </T>
                </p>
              </div>
              <div className="flex w-full shrink-0 items-center gap-2 sm:w-auto sm:justify-end">
                <Button
                  size="xs"
                  variant="destructive-outline"
                  disabled={busy}
                  onClick={() =>
                    requestRevoke(gt`Revoke ${{ name: deviceName(device.client, m) }}?`, () =>
                      revokeDevice(device.proofKeyThumbprint),
                    )
                  }
                >
                  {busy ? gt`Revoking…` : gt`Revoke`}
                </Button>
              </div>
            </div>
          </div>
        );
      })}
    </SettingsSection>
  );
}
