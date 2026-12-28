import type { AuthPairingLink } from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import {
  type AtomCommandResult,
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import { getMessages, T, useGT, useMessages, Var } from "gt-react";
import { useState } from "react";
import { describeDevice } from "@zerux/client-runtime/account-devices";
import { authEnvironment } from "~/state/auth";
import { useAtomCommand } from "~/state/use-atom-command";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "./itemRows";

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
