import type { DesktopOwnServerState, DesktopServerExposureState } from "@zerux/contracts/ipc";
import { resolveEnvironmentMachineKind } from "@zerux/contracts/server";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { T, useGT, useMessages } from "gt-react";
import { type ReactNode, useEffect, useState } from "react";
import { isSignedIn, ownDevice, publishAccount, useAccount } from "~/connect/account";
import { useConnectRecord } from "~/connect/computers";
import { openSignIn } from "~/connect/connectDialogs";
import { hasDesktop } from "~/env";
import { isLoopbackHostname } from "~/environments/primary/target";
import { useUpdateEnvironmentSettings } from "~/hooks/useSettings";
import { authEnvironment } from "~/state/auth";
import { useDesktopUpdateState } from "~/state/desktopUpdate";
import { environmentAtomList, environmentIdsKey } from "~/state/environmentAtomList";
import {
  type EnvironmentPresentation,
  useEnvironments,
  usePrimaryEnvironmentId,
} from "~/state/environments";
import { EnvironmentMachineIcon } from "../EnvironmentMachineIcon";
import { Button } from "../ui/button";
import { getDesktopUpdateButtonTooltip } from "../desktopUpdate.logic";
import { Switch } from "../ui/switch";
import type { AccessComputer } from "@zerux/client-runtime/access-clients";
import { AccessClientsSettings } from "./AccessClientsSettings";
import { OwnServerSettings } from "./OwnServerSettings";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const accessChangesAtom = environmentAtomList("web-settings-access", (environmentId) =>
  authEnvironment.accessChanges({ environmentId, input: null }),
);

/** Who may use the computers of this window, and how they reach each. */
export function AccessSettings() {
  const gt = useGT();
  const searchableSetting = useSearchableSetting();
  const primaryId = usePrimaryEnvironmentId();
  const { environments } = useEnvironments();
  const account = useAccount();
  const [exposure, setExposure] = useState<DesktopServerExposureState | null>(null);
  const [ownServer, setOwnServer] = useState<DesktopOwnServerState | null>(null);
  const shown = environments
    .filter((one) => one.environmentId === primaryId || one.connection.phase === "connected")
    .toSorted(
      (left, right) =>
        Number(right.environmentId === primaryId) - Number(left.environmentId === primaryId),
    );
  const changes = useAtomValue(
    accessChangesAtom(environmentIdsKey(shown.map((one) => one.environmentId))),
  );

  if (shown.length === 0)
    return (
      <SettingsPageContainer>
        <SettingsSection {...searchableSetting("connections-environment")}>
          <SettingsRow
            title={gt`No environment selected`}
            description={gt`Connect an environment to view its settings and access.`}
          />
        </SettingsSection>
      </SettingsPageContainer>
    );

  const published = isSignedIn(account) && account!.reachable;
  // A browser or phone hands on the address it uses itself.
  const primaryAddress = hasDesktop("getServerExposureState")
    ? ownServer?.status === "connected"
      ? `https://${ownServer.domain}`
      : (exposure?.endpointUrl ?? (published ? (ownDevice(account)?.url ?? null) : null))
    : isLoopbackHostname(window.location.hostname)
      ? null
      : window.location.origin;
  const computers = shown.map((one, index): AccessComputer => {
    const event = AsyncResult.getOrElse(changes[index]!, () => null);
    return {
      environmentId: one.environmentId,
      label: one.label,
      machine: resolveEnvironmentMachineKind(one.serverConfig),
      address: one.environmentId === primaryId ? primaryAddress : one.displayUrl,
      approvalRequired: one.serverConfig?.settings.requireConnectDeviceApproval ?? false,
      access: event?.type === "snapshot" ? event.payload : null,
    };
  });

  return (
    <SettingsPageContainer>
      <AccessClientsSettings computers={computers} />
      {shown.map((environment, index) => {
        const isPrimary = environment.environmentId === primaryId;
        return (
          <MachineAccess
            key={environment.environmentId}
            environment={environment}
            isPrimary={isPrimary}
            // A search lands on one section only.
            searchable={index === 0}
          >
            {isPrimary && hasDesktop("getServerExposureState") ? (
              <TailscaleRow exposure={exposure} onChange={setExposure} />
            ) : null}
            {isPrimary && hasDesktop("ownServer") ? (
              <OwnServerSettings state={ownServer} onChange={setOwnServer} />
            ) : null}
            {isPrimary && hasDesktop("account") ? <ZeruxConnectRow /> : null}
          </MachineAccess>
        );
      })}
    </SettingsPageContainer>
  );
}

function MachineAccess({
  environment,
  isPrimary,
  searchable,
  children,
}: {
  readonly environment: EnvironmentPresentation;
  readonly isPrimary: boolean;
  readonly searchable: boolean;
  readonly children: ReactNode;
}) {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const { environmentId, serverConfig } = environment;
  const account = useAccount();
  const updateState = useDesktopUpdateState();
  const throughConnect = useConnectRecord().added.includes(environmentId);
  const updateSettings = useUpdateEnvironmentSettings(environmentId);
  const approval = searchableSetting("connect-device-approval");
  const published = isPrimary && isSignedIn(account) && account!.reachable;

  return (
    <SettingsSection
      {...(searchable ? { id: searchableSetting("connections-environment").id } : {})}
      title={environment.label}
      icon={
        <EnvironmentMachineIcon
          aria-hidden
          kind={resolveEnvironmentMachineKind(serverConfig)}
          className="size-4"
        />
      }
    >
      <SettingsRow
        title={gt`Version`}
        description={
          [serverConfig?.environment.serverVersion, environment.displayUrl]
            .filter(Boolean)
            .join(" · ") || gt`Loading…`
        }
        control={
          isPrimary && updateState?.enabled ? (
            <span className="text-xs text-muted-foreground">
              {getDesktopUpdateButtonTooltip(updateState, m)}
            </span>
          ) : null
        }
      />
      {children}
      {published || throughConnect ? (
        <SettingsRow
          title={approval.title}
          {...(searchable ? { id: approval.id } : {})}
          description={gt`Devices that sign in to your Zerux Connect account wait until someone already connected here approves them.`}
          control={
            <Switch
              aria-label={gt`Require approval for new Zerux Connect devices`}
              checked={serverConfig?.settings.requireConnectDeviceApproval ?? false}
              disabled={!serverConfig}
              onCheckedChange={(enabled) =>
                updateSettings({ requireConnectDeviceApproval: enabled })
              }
            />
          }
        />
      ) : null}
    </SettingsSection>
  );
}

function TailscaleRow({
  exposure,
  onChange,
}: {
  readonly exposure: DesktopServerExposureState | null;
  readonly onChange: (exposure: DesktopServerExposureState) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const [switching, setSwitching] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the desktop shell's state once when the page opens
  useEffect(() => {
    void window.desktopBridge?.getServerExposureState().then(onChange);
  }, [onChange]);

  const change = (enabled: boolean) => {
    setSwitching(true);
    setProblem(null);
    void window
      .desktopBridge!.setTailscaleServeEnabled({ enabled })
      .then(onChange, async (error: unknown) => {
        setProblem(thrownErrorMessage(error, m) ?? String(error));
        onChange(await window.desktopBridge!.getServerExposureState());
      })
      .finally(() => setSwitching(false));
  };

  return (
    <SettingsRow
      {...searchableSetting("tailscale-https")}
      description={
        exposure?.endpointUrl ??
        gt`Use Tailscale to reach this machine from your other devices over your private network. Both devices need Tailscale, signed in to the same account.`
      }
      status={
        problem ? (
          <span className="text-destructive-foreground" role="alert">
            {problem}
          </span>
        ) : null
      }
      control={
        <Switch
          aria-label={gt`Enable Tailscale HTTPS`}
          checked={exposure?.tailscaleServeEnabled ?? false}
          disabled={exposure === null || switching}
          onCheckedChange={change}
        />
      }
    />
  );
}

function ZeruxConnectRow() {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const account = useAccount();
  const [switching, setSwitching] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const signedIn = isSignedIn(account);
  const published = signedIn && account!.reachable;

  const change = (enabled: boolean) => {
    setSwitching(true);
    setRefused(null);
    void window
      .desktopBridge!.account!.setReachable(enabled)
      .then(publishAccount, (error: unknown) =>
        setRefused(thrownErrorMessage(error, m) ?? String(error)),
      )
      .finally(() => setSwitching(false));
  };

  const problem = refused ?? (signedIn ? account?.problem : null);
  return (
    <SettingsRow
      {...searchableSetting("zerux-connect")}
      description={
        !signedIn
          ? gt`Sign in to make this environment available to your other devices through Zerux Connect.`
          : !published
            ? gt`Make this environment available to your other devices through Zerux Connect.`
            : account?.status === "connected"
              ? gt`This environment is available to your other devices through Zerux Connect.`
              : gt`Zerux Connect is on, but other devices cannot reach this environment.`
      }
      status={
        problem ? (
          <span className="text-destructive-foreground" role="alert">
            {problem}
          </span>
        ) : null
      }
      control={
        signedIn ? (
          <Switch
            aria-label={gt`Enable Zerux Connect`}
            checked={published}
            disabled={switching}
            onCheckedChange={change}
          />
        ) : (
          <Button size="sm" variant="outline" disabled={account === null} onClick={openSignIn}>
            <T>Sign in</T>
          </Button>
        )
      }
    />
  );
}
