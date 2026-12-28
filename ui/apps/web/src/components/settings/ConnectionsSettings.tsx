import { resolveEnvironmentMachineKind } from "@zerux/contracts";
import { connectionErrorText, connectionStatusText } from "@zerux/client-runtime/connection";
import { mSource, msg, T, useGT, useMessages, Var } from "gt-react";
import { ChevronsLeftRightEllipsisIcon, EllipsisIcon } from "lucide-react";
import { useState } from "react";

import { AccountComputerRows } from "~/connect/AccountComputerRows";
import { isSignedIn, useAccount } from "~/connect/account";
import { keepOut, setAttempt, useConnectRecord } from "~/connect/computers";
import { openAccount } from "~/connect/connectDialogs";
import { environmentCatalog } from "~/connection/catalog";
import { chooseComputer, hasDesktop } from "~/env";
import type { MessageResolver } from "~/i18n/messages";
import { cn } from "~/lib/utils";
import { type EnvironmentPresentation, useEnvironments } from "~/state/environments";
import { useAtomCommand } from "~/state/use-atom-command";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../ui/alert-dialog";
import { Button, InlineButton } from "../ui/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "../ui/empty";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { Switch } from "../ui/switch";
import { AddEnvironmentDialog } from "./AddEnvironmentDialog";
import { reportAccessFailure } from "./ConnectDevicesSettings";
import {
  ConnectionDiagnosisPanel,
  ConnectionDiagnosisSummary,
  useConnectionDiagnosis,
} from "./ConnectionDiagnosisDetails";
import { EnvironmentRow, environmentTransportLabel } from "./EnvironmentRow";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

/** The computers whose threads this window shows. */
export function ConnectionsSettings() {
  const gt = useGT();
  const searchableSetting = useSearchableSetting();
  const account = useAccount();
  const record = useConnectRecord();
  const { environments } = useEnvironments();
  const remove = useAtomCommand(environmentCatalog.remove, { reportFailure: false });
  const [removing, setRemoving] = useState<EnvironmentPresentation | null>(null);
  const saved = environments.filter((one) => one.entry.target._tag === "BearerConnectionTarget");
  const deviceOf = (environmentId: string | undefined) =>
    account?.devices.find((device) => device.environmentId === environmentId);

  const confirmRemove = async (environment: EnvironmentPresentation) => {
    setRemoving(null);
    const device = deviceOf(environment.environmentId);
    if (device) {
      keepOut(environment.environmentId);
      setAttempt(device.id, null);
    }
    const result = await remove(environment.environmentId);
    await reportAccessFailure(gt`Could not remove ${{ label: environment.label }}`, result);
  };

  return (
    <SettingsPageContainer>
      {chooseComputer ? (
        <SettingsSection id="this-app" title={gt`This app`}>
          <SettingsRow
            {...searchableSetting("choose-computer")}
            description={gt`Open Zerux on another of your computers, or sign out of your account.`}
            control={
              <Button size="sm" variant="outline" onClick={chooseComputer}>
                <T>Choose</T>
              </Button>
            }
          />
        </SettingsSection>
      ) : null}
      {hasDesktop("setConnectionCatalog") ? (
        <SettingsSection
          {...searchableSetting("remote-environments")}
          title={gt`Environments`}
          headerAction={<AddEnvironmentDialog />}
        >
          {saved.map((environment) => (
            <SavedEnvironmentRow
              key={environment.environmentId}
              environment={environment}
              throughConnect={record.added.includes(environment.environmentId)}
              onRemove={() => setRemoving(environment)}
            />
          ))}
          <AccountComputerRows
            empty={
              saved.length === 0 ? (
                <Empty className="min-h-52">
                  <EmptyMedia variant="icon">
                    <ChevronsLeftRightEllipsisIcon />
                  </EmptyMedia>
                  <EmptyHeader>
                    <EmptyTitle>
                      <T>No saved remote environments</T>
                    </EmptyTitle>
                    <EmptyDescription>
                      <T>
                        Click “Add environment” to pair another environment, or connect one from
                        Zerux Connect.
                      </T>
                    </EmptyDescription>
                  </EmptyHeader>
                </Empty>
              ) : null
            }
          />
        </SettingsSection>
      ) : null}
      <RemoveEnvironmentDialog
        environment={removing}
        inAccount={isSignedIn(account) && deviceOf(removing?.environmentId) !== undefined}
        onCancel={() => setRemoving(null)}
        onConfirm={(environment) => void confirmRemove(environment)}
      />
    </SettingsPageContainer>
  );
}

function savedEnvironmentStatus(
  environment: EnvironmentPresentation,
  resolve: MessageResolver = mSource,
): string {
  const { connection } = environment;
  if (!environment.entry.enabled && connection.phase !== "unsupported")
    return resolve(msg({ context: "environment switched off" })`Off`);
  const error = connectionErrorText(connection, resolve);
  switch (connection.phase) {
    case "connected":
      return resolve(msg("Connected"));
    case "connecting":
      return resolve(msg("Connecting"));
    case "reconnecting":
      return error ? resolve(msg`Reconnecting: ${{ error }}`) : resolve(msg("Reconnecting"));
    case "unsupported":
      return resolve(msg("Client not supported"));
    case "error":
      return error
        ? resolve(msg`Connection failed: ${{ error }}`)
        : resolve(msg("Connection failed"));
    case "offline":
      return resolve(msg("Offline"));
    case "available":
      return resolve(msg("Not connected"));
  }
}

function SavedEnvironmentRow({
  environment,
  throughConnect,
  onRemove,
}: {
  readonly environment: EnvironmentPresentation;
  readonly throughConnect: boolean;
  readonly onRemove: () => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const { environmentId, label, connection } = environment;
  const unsupported = connection.phase === "unsupported";
  const enabled = environment.entry.enabled && !unsupported;
  const { diagnosis, state } = useConnectionDiagnosis(environment);
  const setEnabled = useAtomCommand(environmentCatalog.setEnabled, { reportFailure: false });
  const retry = useAtomCommand(environmentCatalog.retryNow, { reportFailure: false });
  const [detailsOpen, setDetailsOpen] = useState(false);
  const failing = connection.phase === "error" || connection.phase === "reconnecting";
  const subtitle = [
    throughConnect ? "Zerux Connect" : environmentTransportLabel(environment, null, m),
    // The headline below names the failure in full.
    diagnosis ? null : savedEnvironmentStatus(environment, m),
  ]
    .filter(Boolean)
    .join(" · ");

  const switchTo = async (next: boolean) => {
    const result = await setEnabled({ environmentId, enabled: next });
    await reportAccessFailure(gt`Could not change ${{ computer: label }}`, result);
  };

  return (
    <EnvironmentRow
      kind={resolveEnvironmentMachineKind(environment.serverConfig)}
      label={label}
      dimmed={!enabled}
      subtitle={
        <SharedTooltipTrigger
          render={<span className={cn(enabled && failing && !diagnosis && "text-destructive")} />}
          label={
            unsupported
              ? (connectionErrorText(connection, m) ?? connectionStatusText(connection, m))
              : enabled
                ? connectionStatusText(connection, m)
                : gt`Switched off`
          }
        >
          {subtitle}
        </SharedTooltipTrigger>
      }
      below={
        diagnosis ? (
          <ConnectionDiagnosisSummary
            diagnosis={diagnosis}
            retryAt={state.phase === "backoff" ? state.retryAt : null}
            attempt={state.attempt}
            expanded={detailsOpen}
            onToggle={() => setDetailsOpen((open) => !open)}
          />
        ) : null
      }
      detail={
        diagnosis && detailsOpen ? (
          <ConnectionDiagnosisPanel
            hostLabel={label}
            diagnosis={diagnosis}
            onRetry={() => void retry(environmentId)}
            onAddRoute={null}
          />
        ) : null
      }
    >
      <SharedTooltipTrigger
        render={
          <Switch
            size="sm"
            checked={enabled}
            disabled={unsupported}
            aria-label={enabled ? gt`Switch off ${{ label }}` : gt`Switch on ${{ label }}`}
            onCheckedChange={(next) => void switchTo(next)}
          />
        }
        label={unsupported ? gt`Client not supported` : enabled ? gt`Switch off` : gt`Switch on`}
      />
      <Menu>
        <MenuTrigger
          render={
            <Button
              type="button"
              variant="ghost-muted"
              size="icon-xs"
              aria-label={gt`More actions for ${{ label }}`}
            />
          }
        >
          <EllipsisIcon className="size-3.5" />
        </MenuTrigger>
        <MenuPopup align="end">
          <MenuItem variant="destructive" onClick={onRemove}>
            <T>Remove from this device…</T>
          </MenuItem>
        </MenuPopup>
      </Menu>
    </EnvironmentRow>
  );
}

function RemoveEnvironmentDialog({
  environment,
  inAccount,
  onCancel,
  onConfirm,
}: {
  readonly environment: EnvironmentPresentation | null;
  readonly inAccount: boolean;
  readonly onCancel: () => void;
  readonly onConfirm: (environment: EnvironmentPresentation) => void;
}) {
  const settingsLink = (
    <InlineButton
      onClick={() => {
        onCancel();
        openAccount("connect");
      }}
    >
      <T>Zerux Connect settings</T>
    </InlineButton>
  );
  return (
    <AlertDialog
      open={environment !== null}
      onOpenChange={(open) => (open ? undefined : onCancel())}
    >
      {environment ? (
        <AlertDialogPopup>
          <AlertDialogHeader>
            <AlertDialogTitle>
              <T>
                Remove <Var>{environment.label}</Var> from this device?
              </T>
            </AlertDialogTitle>
            <AlertDialogDescription>
              <T>This forgets its pairing, credentials, and cached threads here.</T>
            </AlertDialogDescription>
            {inAccount ? (
              <AlertDialogDescription>
                <T>
                  It stays on your Zerux Connect account. To deregister it there, use{" "}
                  <Var>{settingsLink}</Var>.
                </T>
              </AlertDialogDescription>
            ) : null}
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose render={<Button variant="outline" />}>
              <T>Cancel</T>
            </AlertDialogClose>
            <Button variant="destructive" onClick={() => onConfirm(environment)}>
              <T>Remove from this device</T>
            </Button>
          </AlertDialogFooter>
        </AlertDialogPopup>
      ) : null}
    </AlertDialog>
  );
}
