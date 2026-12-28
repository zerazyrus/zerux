import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { T } from "gt-react";
import { useState } from "react";
import { useUpdateEnvironmentSettings } from "~/hooks/useSettings";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../ui/alert-dialog";
import { Button } from "../ui/button";
import { Checkbox } from "../ui/checkbox";
import { Spinner } from "../ui/spinner";

export interface RevokeRequest {
  readonly title: string;
  readonly message: string;
  readonly confirm: string;
  /** A revoked device of the account would connect again by itself. */
  readonly comesBack: boolean;
  /** The one computer where the dialog offers to require approval first, which prevents that. */
  readonly approvalOffOn: EnvironmentId | null;
  /** Resolves once the attempt finished, failed or not. */
  readonly revoke: () => Promise<void>;
}

/** Asks before anything is revoked. */
export function RevokeDialog({
  request,
  onClose,
}: {
  readonly request: RevokeRequest | null;
  readonly onClose: () => void;
}) {
  return (
    <AlertDialog
      open={request !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      {request ? (
        <RevokeDialogPopup key={request.title} request={request} onClose={onClose} />
      ) : null}
    </AlertDialog>
  );
}

function RevokeDialogPopup({
  request,
  onClose,
}: {
  readonly request: RevokeRequest;
  readonly onClose: () => void;
}) {
  const [turnOnApproval, setTurnOnApproval] = useState(true);
  const [busy, setBusy] = useState(false);
  const updateSettings = useUpdateEnvironmentSettings(request.approvalOffOn);
  const requireApproval = () =>
    new Promise<boolean>((resolve) =>
      updateSettings(
        { requireConnectDeviceApproval: true },
        { onSaved: () => resolve(true), onFailed: () => resolve(false) },
      ),
    );

  const confirm = async () => {
    setBusy(true);
    if (request.approvalOffOn !== null && turnOnApproval && !(await requireApproval())) {
      setBusy(false);
      return;
    }
    await request.revoke();
    setBusy(false);
    onClose();
  };

  return (
    <AlertDialogPopup>
      <AlertDialogHeader>
        <AlertDialogTitle>{request.title}</AlertDialogTitle>
        <AlertDialogDescription>
          {request.message}
          {request.comesBack ? (
            <span className="mt-2 block">
              <T>
                Approval for new devices is off, so a revoked device signed in to your Zerux Connect
                account can connect again on its own.
              </T>
            </span>
          ) : null}
        </AlertDialogDescription>
        {request.approvalOffOn === null ? null : (
          <label className="mt-2 flex cursor-pointer items-start gap-3">
            <Checkbox
              className="mt-0.5"
              checked={turnOnApproval}
              disabled={busy}
              onCheckedChange={(checked) => setTurnOnApproval(checked === true)}
            />
            <span className="min-w-0">
              <span className="block text-sm font-medium text-foreground">
                <T>Require approval for new devices</T>
              </span>
              <span className="block text-xs text-muted-foreground">
                <T>The device has to be approved here before it can connect again.</T>
              </span>
            </span>
          </label>
        )}
      </AlertDialogHeader>
      <AlertDialogFooter>
        <AlertDialogClose disabled={busy} render={<Button variant="outline" disabled={busy} />}>
          <T>Cancel</T>
        </AlertDialogClose>
        <Button variant="destructive" disabled={busy} onClick={() => void confirm()}>
          {busy && <Spinner size="sm" />}
          {request.confirm}
        </Button>
      </AlertDialogFooter>
    </AlertDialogPopup>
  );
}
