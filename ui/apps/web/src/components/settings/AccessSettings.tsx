import {
  type DesktopOwnServerState,
  type DesktopServerExposureState,
  EnvironmentId,
  resolveEnvironmentMachineKind,
} from "@zerux/contracts";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { EMPTY_AUTH_ACCESS_SNAPSHOT } from "@zerux/client-runtime/state/auth";
import { useSearch } from "@tanstack/react-router";
import { T, useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { isSignedIn, ownDevice, publishAccount, useAccount } from "~/connect/account";
import { useConnectRecord } from "~/connect/computers";
import { openSignIn } from "~/connect/connectDialogs";
import { hasDesktop } from "~/env";
import { isLoopbackHostname } from "~/environments/primary/target";
import { useUpdateEnvironmentSettings } from "~/hooks/useSettings";
import { authEnvironment } from "~/state/auth";
import {
  type EnvironmentPresentation,
  useEnvironments,
  usePrimaryEnvironmentId,
} from "~/state/environments";
import { useEnvironmentQuery } from "~/state/query";
import { textDirection } from "~/textDirection";
import { EnvironmentMachineIcon } from "../EnvironmentMachineIcon";
import { Button } from "../ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { AuthorizedClientsSettings } from "./AuthorizedClientsSettings";
import { ConnectDevicesSettings } from "./ConnectDevicesSettings";
import { OwnServerSettings } from "./OwnServerSettings";
import {
  type ConnectDeviceRevokeRequest,
  RevokeConnectDeviceDialog,
} from "./RevokeConnectDeviceDialog";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

/** Who may use a computer of this window, and how they reach it. */
export function AccessSettings() {
  const gt = useGT();
  const searchableSetting = useSearchableSetting();
  const linkedId = useSearch({
    strict: false,
    select: (search) =>
      typeof search.machine === "string" ? EnvironmentId.make(search.machine) : null,
  });
  const primaryId = usePrimaryEnvironmentId();
  const { environments } = useEnvironments();
  const [picked, setPicked] = useState(linkedId);
  const candidates = environments.filter(
    (one) => one.environmentId === primaryId || one.connection.phase === "connected",
  );
  const environment =
    candidates.find((one) => one.environmentId === picked) ??
    candidates.find((one) => one.environmentId === primaryId) ??
    candidates[0];

  if (!environment)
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
  return (
    <SettingsPageContainer>
      {candidates.length > 1 ? (
        <div className="flex min-w-0 items-center gap-1.5 px-3 text-sm text-muted-foreground sm:px-4">
          <span className="shrink-0">
            <T>Showing access for</T>
          </span>
          <Select
            value={environment.environmentId}
            onValueChange={(next) => (next === null ? undefined : setPicked(next))}
          >
            <SelectTrigger size="sm" className="w-auto max-w-72" aria-label={gt`Environment`}>
              <SelectValue>
                <span dir={textDirection(environment.label)}>{environment.label}</span>
              </SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              {candidates.map((one) => (
                <SelectItem hideIndicator key={one.environmentId} value={one.environmentId}>
                  <span className="flex min-w-0 items-center gap-2">
                    <EnvironmentMachineIcon
                      aria-hidden
                      kind={resolveEnvironmentMachineKind(one.serverConfig)}
                      className="size-3.5 shrink-0"
                    />
                    <span className="min-w-0 truncate" dir={textDirection(one.label)}>
                      {one.label}
                    </span>
                  </span>
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        </div>
      ) : null}
      {/* Keyed so pairing codes and pending work never carry over to another computer. */}
      <MachineAccess
        key={environment.environmentId}
        environment={environment}
        isPrimary={environment.environmentId === primaryId}
      />
    </SettingsPageContainer>
  );
}

function MachineAccess({
  environment,
  isPrimary,
}: {
  readonly environment: EnvironmentPresentation;
  readonly isPrimary: boolean;
}) {
  const gt = useGT();
  const searchableSetting = useSearchableSetting();
  const { environmentId, serverConfig } = environment;
  const onHost = isPrimary && hasDesktop("getServerExposureState");
  const account = useAccount();
  const throughConnect = useConnectRecord().added.includes(environmentId);
  const [exposure, setExposure] = useState<DesktopServerExposureState | null>(null);
  const [ownServer, setOwnServer] = useState<DesktopOwnServerState | null>(null);
  const access = useEnvironmentQuery(authEnvironment.accessChanges({ environmentId, input: null }));
  const { clientSessions, pairingLinks, connectDevices } =
    access.data?.payload ?? EMPTY_AUTH_ACCESS_SNAPSHOT;
  const updateSettings = useUpdateEnvironmentSettings(environmentId);
  const approvalRequired = serverConfig?.settings.requireConnectDeviceApproval ?? false;
  const [pendingRevoke, setPendingRevoke] = useState<ConnectDeviceRevokeRequest | null>(null);

  const published = isPrimary && isSignedIn(account) && account!.reachable;
  // A browser or phone hands on the address it uses itself.
  const address = !isPrimary
    ? environment.displayUrl
    : onHost
      ? ownServer?.status === "connected"
        ? `https://${ownServer.domain}`
        : (exposure?.endpointUrl ?? (published ? (ownDevice(account)?.url ?? null) : null))
      : isLoopbackHostname(window.location.hostname)
        ? null
        : window.location.origin;

  const isOfAccount = (link: { readonly subject: string }) => link.subject === "cloud-connect";
  const requests = pairingLinks.filter(isOfAccount);
  const devices = connectDevices ?? [];
  // With approval off a revoked device of the account signs straight back in.
  const requestRevoke = (title: string, ofAccount: boolean, revoke: () => Promise<void>) => {
    if (ofAccount && serverConfig && !approvalRequired) setPendingRevoke({ title, revoke });
    else void revoke();
  };

  return (
    <>
      <SettingsSection
        {...searchableSetting("connections-environment")}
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
        />
        {onHost ? <TailscaleRow exposure={exposure} onChange={setExposure} /> : null}
        {isPrimary && hasDesktop("ownServer") ? (
          <OwnServerSettings state={ownServer} onChange={setOwnServer} />
        ) : null}
        {isPrimary && hasDesktop("account") ? <ZeruxConnectRow /> : null}
        {published || throughConnect ? (
          <SettingsRow
            {...searchableSetting("connect-device-approval")}
            description={gt`Devices that sign in to your Zerux Connect account wait until someone already connected here approves them.`}
            control={
              <Switch
                aria-label={gt`Require approval for new Zerux Connect devices`}
                checked={approvalRequired}
                disabled={!serverConfig}
                onCheckedChange={(enabled) =>
                  updateSettings({ requireConnectDeviceApproval: enabled })
                }
              />
            }
          />
        ) : null}
      </SettingsSection>
      <AuthorizedClientsSettings
        environmentId={environmentId}
        address={address}
        sessions={clientSessions}
        links={pairingLinks.filter((link) => !isOfAccount(link))}
        requestRevoke={requestRevoke}
      />
      {requests.length > 0 || devices.length > 0 ? (
        <ConnectDevicesSettings
          environmentId={environmentId}
          requests={requests}
          devices={devices}
          requestRevoke={(title, revoke) => requestRevoke(title, true, revoke)}
        />
      ) : null}
      <RevokeConnectDeviceDialog
        request={pendingRevoke}
        onClose={() => setPendingRevoke(null)}
        requireApproval={() =>
          new Promise((resolve) =>
            updateSettings(
              { requireConnectDeviceApproval: true },
              { onSaved: () => resolve(true), onFailed: () => resolve(false) },
            ),
          )
        }
      />
    </>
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
