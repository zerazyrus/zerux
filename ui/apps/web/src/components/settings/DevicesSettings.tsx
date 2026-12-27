import type {
  AuthClientSession,
  AuthPairingLink,
  AuthPairingCredentialResult,
  DesktopOwnServerState,
  DesktopServerExposureState,
  EnvironmentId,
} from "@zerux/contracts";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { formatRelativeTimeLabel } from "@zerux/client-runtime/relative-time";
import { EMPTY_AUTH_ACCESS_SNAPSHOT } from "@zerux/client-runtime/state/auth";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import * as DateTime from "effect/DateTime";
import { getMessages, T, useGT, useMessages } from "gt-react";
import { CheckIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { chooseComputer, hasDesktop } from "~/env";
import { isLoopbackHostname } from "~/environments/primary/target";
import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { useNowMinute } from "~/hooks/useNowMinute";
import { authEnvironment } from "~/state/auth";
import { usePrimaryEnvironmentId } from "~/state/environments";
import { useEnvironmentQuery } from "~/state/query";
import { useAtomCommand } from "~/state/use-atom-command";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { QRCodeSvg } from "../ui/qr-code";
import { Switch } from "../ui/switch";
import { toastManager } from "../ui/toast";
import { AccountSettings } from "./AccountSettings";
import { OtherComputersSettings } from "./OtherComputersSettings";
import { OwnServerSettings } from "./OwnServerSettings";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

/** Only a code from Settings makes such a session; the app's own window is "desktop". */
const isPaired = (session: AuthClientSession) => session.subject === "one-time-token";

export function DevicesSettingsPanel() {
  const environmentId = usePrimaryEnvironmentId();
  if (environmentId === null) return null;
  return <DevicesSettings environmentId={environmentId} />;
}

function DevicesSettings({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const canSwitch = hasDesktop("setTailscaleServeEnabled");
  const [exposure, setExposure] = useState<DesktopServerExposureState | null>(null);
  const [ownServer, setOwnServer] = useState<DesktopOwnServerState | null>(null);
  const [switching, setSwitching] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the desktop shell's state once when the page opens
  useEffect(() => {
    if (!canSwitch) return;
    void window.desktopBridge?.getServerExposureState().then(setExposure);
  }, [canSwitch]);

  const switchAccess = (enabled: boolean) => {
    setSwitching(true);
    setProblem(null);
    void window
      .desktopBridge!.setTailscaleServeEnabled({ enabled })
      .then(setExposure, async (error: unknown) => {
        setProblem(thrownErrorMessage(error, m) ?? String(error));
        setExposure(await window.desktopBridge!.getServerExposureState());
      })
      .finally(() => setSwitching(false));
  };

  // A phone hands on the address it uses itself.
  const address = canSwitch
    ? ownServer?.status === "connected"
      ? `https://${ownServer.domain}`
      : (exposure?.endpointUrl ?? null)
    : isLoopbackHostname(window.location.hostname)
      ? null
      : window.location.origin;

  return (
    <SettingsPageContainer>
      {hasDesktop("account") ? <AccountSettings /> : null}
      {chooseComputer ? (
        <SettingsSection id="phone" title={gt`This phone`}>
          <SettingsRow
            {...searchableSetting("devices-choose")}
            description={gt`Open Zerux on another of your computers, or sign out of your account.`}
            control={
              <Button size="sm" variant="outline" onClick={chooseComputer}>
                <T>Choose</T>
              </Button>
            }
          />
        </SettingsSection>
      ) : null}
      {hasDesktop("setConnectionCatalog") ? <OtherComputersSettings /> : null}
      <SettingsSection id="remote-access" title={gt`Access from other devices`}>
        {canSwitch ? (
          <SettingsRow
            {...searchableSetting("devices-tailscale")}
            description={gt`Use Zerux on this computer from your phone or another computer, over your private Tailscale network. Both devices need Tailscale, signed in to the same account. Zerux has to stay open, and this computer awake.`}
            status={
              problem ? (
                <span className="text-destructive-foreground" role="alert">
                  {problem}
                </span>
              ) : (
                exposure?.endpointUrl
              )
            }
            control={
              <Switch
                aria-label={gt`Access through Tailscale`}
                checked={exposure?.tailscaleServeEnabled ?? false}
                disabled={exposure === null || switching}
                onCheckedChange={switchAccess}
              />
            }
          />
        ) : null}
        {hasDesktop("ownServer") ? (
          <OwnServerSettings state={ownServer} onChange={setOwnServer} />
        ) : null}
        <SettingsRow
          {...searchableSetting("devices-pair")}
          description={
            address === null
              ? gt`Turn on one of the ways above in the Zerux app on this computer first.`
              : gt`Shows a code to scan. A paired device can do everything you can do here, terminals included.`
          }
          control={<PairButton environmentId={environmentId} address={address} />}
        />
      </SettingsSection>
      <DeviceList environmentId={environmentId} />
    </SettingsPageContainer>
  );
}

function useAccess(environmentId: EnvironmentId) {
  const access = useEnvironmentQuery(authEnvironment.accessChanges({ environmentId, input: null }));
  return access.data?.payload ?? EMPTY_AUTH_ACCESS_SNAPSHOT;
}

/** Lets a waiting device in, or turns it away. */
function ApprovalButtons({
  environmentId,
  link,
}: {
  readonly environmentId: EnvironmentId;
  readonly link: AuthPairingLink;
}) {
  const gt = useGT();
  const approve = useAtomCommand(authEnvironment.approveDevice, { reportFailure: false });
  const refuse = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const [answered, setAnswered] = useState(false);

  const answer = async (allow: boolean) => {
    setAnswered(true);
    const result = allow
      ? await approve({ environmentId, input: { pairingLinkId: link.id } })
      : await refuse({ environmentId, input: { id: link.id } });
    if (result._tag === "Success" || isAtomCommandInterrupted(result)) return;
    setAnswered(false);
    toastManager.add({
      type: "error",
      title: gt`Could not answer the device`,
      description: atomCommandFailureMessage(result, await getMessages()),
    });
  };

  return (
    <>
      <Button size="sm" variant="outline" disabled={answered} onClick={() => void answer(false)}>
        <T>Refuse</T>
      </Button>
      <Button size="sm" disabled={answered} onClick={() => void answer(true)}>
        <T>Approve</T>
      </Button>
    </>
  );
}

interface OpenPairing {
  readonly credential: AuthPairingCredentialResult;
  /** The sessions there were before, so a new one is the device that used the code. */
  readonly known: ReadonlySet<string>;
}

function PairButton({
  environmentId,
  address,
}: {
  readonly environmentId: EnvironmentId;
  readonly address: string | null;
}) {
  const gt = useGT();
  const { clientSessions: sessions, pairingLinks } = useAccess(environmentId);
  const create = useAtomCommand(authEnvironment.createPairingCredential, { reportFailure: false });
  const revoke = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const { copyToClipboard, isCopied } = useCopyToClipboard();
  const [pairing, setPairing] = useState<OpenPairing | null>(null);
  const [open, setOpen] = useState(false);
  const [creating, setCreating] = useState(false);

  const start = async () => {
    setCreating(true);
    const known = new Set<string>(sessions.map((session) => session.sessionId));
    const result = await create({ environmentId, input: {} });
    setCreating(false);
    if (result._tag === "Success") {
      setPairing({ credential: result.value, known });
      setOpen(true);
    } else if (!isAtomCommandInterrupted(result)) {
      toastManager.add({
        type: "error",
        title: gt`Could not make a pairing code`,
        description: atomCommandFailureMessage(result, await getMessages()),
      });
    }
  };

  const device = pairing
    ? sessions.find((session) => isPaired(session) && !pairing.known.has(session.sessionId))
    : undefined;
  const waiting = pairing
    ? pairingLinks.find((link) => link.id === pairing.credential.id && link.connectDeviceRequest)
    : undefined;
  const waitingName = waiting?.connectDeviceRequest?.client?.label ?? gt`Unknown device`;
  const close = () => {
    setOpen(false);
    // An unused code would let someone in for ten more minutes.
    if (pairing && !device) void revoke({ environmentId, input: { id: pairing.credential.id } });
  };
  const link = pairing && address ? `${address}/pair#token=${pairing.credential.credential}` : "";

  return (
    <>
      <Button
        size="xs"
        variant="outline"
        disabled={address === null || creating}
        onClick={() => void start()}
      >
        <T>Pair a device</T>
      </Button>
      <Dialog open={open} onOpenChange={(next) => (next ? undefined : close())}>
        <DialogPopup className="max-w-sm">
          <DialogHeader>
            <DialogTitle>
              {device
                ? gt`Device paired`
                : waiting
                  ? gt`Approve ${{ device: waitingName }}?`
                  : gt`Pair a device`}
            </DialogTitle>
            <DialogDescription>
              {device
                ? gt`${{ device: device.client.label ?? gt`The device` }} can use Zerux on this computer now.`
                : waiting
                  ? gt`Approve only if your device shows this number. An approved device can do everything you can do here, terminals included.`
                  : gt`Scan this with the Zerux app or the camera of your phone. The code works once, for 10 minutes.`}
            </DialogDescription>
          </DialogHeader>
          <DialogPanel className="flex flex-col items-center gap-3">
            {device ? (
              <CheckIcon aria-hidden className="size-12 text-success-foreground" />
            ) : waiting ? (
              <span className="font-mono text-4xl font-semibold tracking-widest">
                {waiting.connectDeviceRequest?.verificationCode}
              </span>
            ) : (
              <>
                <QRCodeSvg
                  value={link}
                  size={232}
                  level="M"
                  marginSize={3}
                  title={gt`Pairing code`}
                />
                <p className="text-center text-xs text-muted-foreground">
                  <T>On another computer, use the link, or type this address and code:</T>
                </p>
                <p className="select-text text-center font-mono text-sm">
                  {address?.replace(/^https:\/\//, "")}
                  <br />
                  {pairing?.credential.credential}
                </p>
              </>
            )}
          </DialogPanel>
          <DialogFooter>
            {waiting && !device ? (
              <ApprovalButtons key={waiting.id} environmentId={environmentId} link={waiting} />
            ) : (
              <>
                {device ? null : (
                  <Button variant="outline" onClick={() => copyToClipboard(link)}>
                    {isCopied ? gt`Copied` : gt`Copy link`}
                  </Button>
                )}
                <Button onClick={close}>{device ? gt`Done` : gt`Cancel`}</Button>
              </>
            )}
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    </>
  );
}

function DeviceList({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useGT();
  const { clientSessions, pairingLinks } = useAccess(environmentId);
  const sessions = clientSessions.filter(isPaired);
  const waiting = pairingLinks.filter((link) => link.connectDeviceRequest);
  const others = sessions.filter((session) => !session.current);
  const revokeOthers = useAtomCommand(authEnvironment.revokeOtherClients, { reportFailure: false });

  const removeAll = async () => {
    const result = await revokeOthers({ environmentId, input: null });
    if (result._tag !== "Success" && !isAtomCommandInterrupted(result))
      toastManager.add({
        type: "error",
        title: gt`Could not remove the devices`,
        description: atomCommandFailureMessage(result, await getMessages()),
      });
  };

  return (
    <SettingsSection
      id="paired-devices"
      title={gt`Paired devices`}
      headerAction={
        others.length > 1 ? (
          <Button size="xs" variant="destructive-outline" onClick={() => void removeAll()}>
            <T>Remove all others</T>
          </Button>
        ) : null
      }
    >
      {waiting.map((link) => (
        <SettingsRow
          key={link.id}
          title={link.connectDeviceRequest?.client?.label ?? gt`Unknown device`}
          description={gt`Waits for your approval. Approve only if it shows the number ${{ code: link.connectDeviceRequest?.verificationCode ?? "" }}.`}
          control={<ApprovalButtons environmentId={environmentId} link={link} />}
        />
      ))}
      {sessions.length === 0 && waiting.length === 0 ? (
        <SettingsRow
          title={gt`No devices yet`}
          description={gt`A device you pair is listed here. One that is not used for 30 days has to pair again.`}
        />
      ) : (
        sessions.map((session) => (
          <DeviceRow key={session.sessionId} environmentId={environmentId} session={session} />
        ))
      )}
    </SettingsSection>
  );
}

function DeviceRow({
  environmentId,
  session,
}: {
  readonly environmentId: EnvironmentId;
  readonly session: AuthClientSession;
}) {
  const gt = useGT();
  const m = useMessages();
  useNowMinute();
  const [removing, setRemoving] = useState(false);
  const revoke = useAtomCommand(authEnvironment.revokeClient, { reportFailure: false });
  const label = session.client.label ?? gt`Unknown device`;
  const kind = [session.client.browser, session.client.os].filter(Boolean).join(" · ");
  const seen = session.lastConnectedAt ?? session.issuedAt;

  const remove = async () => {
    setRemoving(true);
    const result = await revoke({ environmentId, input: { sessionId: session.sessionId } });
    setRemoving(false);
    if (result._tag !== "Success" && !isAtomCommandInterrupted(result))
      toastManager.add({
        type: "error",
        title: gt`Could not remove ${{ device: label }}`,
        description: atomCommandFailureMessage(result, await getMessages()),
      });
  };

  return (
    <SettingsRow
      title={label}
      description={kind}
      status={
        session.connected
          ? gt`Connected`
          : gt`Last used ${{ time: formatRelativeTimeLabel(DateTime.formatIso(seen), m) }}`
      }
      control={
        session.current ? (
          <span className="text-xs text-muted-foreground">
            <T>This device</T>
          </span>
        ) : (
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={removing}
            aria-label={gt`Remove ${{ device: label }}`}
            onClick={() => void remove()}
          >
            <T>Remove</T>
          </Button>
        )
      }
    />
  );
}
