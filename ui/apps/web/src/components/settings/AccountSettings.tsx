import type { DesktopAccountDevice, DesktopAccountState } from "@zerux/contracts";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import { getMessages, T, useGT, useMessages } from "gt-react";
import { useEffect, useEffectEvent, useState } from "react";

import { requestConfirmDialog } from "~/confirmDialog";
import { environmentCatalog } from "~/connection/catalog";
import { connectPairing } from "~/connection/onboarding";
import { useEnvironments } from "~/state/environments";
import { useAtomCommand } from "~/state/use-atom-command";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Switch } from "../ui/switch";
import { toastManager } from "../ui/toast";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const GUIDE_URL = "https://github.com/zerazyrus/zerux/blob/main/docs/account-server.md";
const REFRESH_MS = 1_500;

type Account = NonNullable<NonNullable<typeof window.desktopBridge>["account"]>;

/** What the action says went wrong, or what it threw; null when all went well. */
async function failureOf(
  action: () => Promise<string | null>,
  m: ReturnType<typeof useMessages>,
): Promise<string | null> {
  try {
    return await action();
  } catch (error) {
    return thrownErrorMessage(error, m) ?? String(error);
  }
}

/** Signing in, and the computers that are signed in to the same account. */
export function AccountSettings() {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const [state, setState] = useState<DesktopAccountState | null>(null);
  const [typed, setTyped] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = useEffectEvent(() => {
    if (!busy) void window.desktopBridge?.account?.getState().then(setState);
  });
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- follows the account, which the desktop shell only tells about when asked
  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, REFRESH_MS);
    return () => clearInterval(timer);
  }, []);

  const run = async (action: (account: Account) => Promise<DesktopAccountState | void>) => {
    const account = window.desktopBridge?.account;
    if (!account) return;
    setBusy(true);
    setRefused(null);
    const failure = await failureOf(async () => {
      await action(account);
      setState(await account.getState());
      return null;
    }, m);
    setRefused(failure);
    setBusy(false);
  };

  const server = typed ?? state?.server.replace(/^https:\/\/|\/$/g, "") ?? "";
  const signedIn = state?.status === "connected" || state?.status === "connecting";
  const own = state?.devices.find((device) => device.id === state.own);
  const problem = refused ?? state?.problem ?? null;
  const problemText = problem ? (
    <span className="block text-destructive-foreground" role="alert">
      {problem}
    </span>
  ) : null;

  if (!signedIn) {
    const signingIn = state?.status === "signing-in";
    return (
      <SettingsSection id="account" title={gt`Account`}>
        <SettingsRow
          {...searchableSetting("devices-account")}
          description={gt`Sign in with the same Google account on each of your computers and in the iPhone app, and they find each other. A new one gets in only after you approve it on a computer that is in already.`}
          status={
            <>
              {signingIn ? gt`Finish signing in in your browser.` : null}
              {problemText}
            </>
          }
          control={
            signingIn ? (
              <Button
                size="xs"
                variant="outline"
                onClick={() => void run((account) => account.cancelSignIn())}
              >
                <T>Cancel</T>
              </Button>
            ) : (
              <Button
                size="xs"
                disabled={state === null || busy || !server.trim()}
                onClick={() => void run((account) => account.signIn(server))}
              >
                <T>Sign in with Google</T>
              </Button>
            )
          }
        >
          <div className="mt-3 flex flex-wrap items-end gap-2 pb-1">
            <label className="min-w-64 flex-1 space-y-1 text-xs text-muted-foreground">
              <T>Account server</T>
              <Input
                size="sm"
                autoCapitalize="none"
                autoCorrect="off"
                disabled={signingIn || busy}
                placeholder="connect.example.com"
                spellCheck={false}
                value={server}
                onChange={(event) => setTyped(event.currentTarget.value)}
              />
            </label>
            <Button
              size="xs"
              variant="ghost"
              render={<a href={GUIDE_URL} rel="noreferrer" target="_blank" />}
            >
              <T>Setup guide</T>
            </Button>
          </div>
        </SettingsRow>
      </SettingsSection>
    );
  }

  const signOut = async () => {
    const confirmed = await requestConfirmDialog(
      gt`Sign out on this computer?
Your other computers can no longer use this one through the account.`,
      { variant: "destructive" },
    );
    if (confirmed) await run((account) => account.signOut());
  };

  return (
    <SettingsSection id="account" title={gt`Account`}>
      <SettingsRow
        {...searchableSetting("devices-account")}
        description={state.email ?? server}
        status={
          <>
            {state.status === "connecting" ? gt`Connecting…` : null}
            {problemText}
          </>
        }
        control={
          <Button size="xs" variant="outline" disabled={busy} onClick={() => void signOut()}>
            <T>Sign out</T>
          </Button>
        }
      />
      {own?.waiting ? (
        <SettingsRow
          title={gt`Waiting for approval`}
          description={gt`On a computer that is signed in already, open Settings > Devices and approve this one. It shows the same number.`}
          control={
            <span className="font-mono text-2xl font-semibold tracking-widest">{own.waiting}</span>
          }
        />
      ) : (
        <SettingsRow
          title={gt`Let my other computers use this one`}
          description={gt`They can do everything you can do here, terminals included. Zerux has to stay open, and this computer awake.`}
          status={
            state.reachable && state.status === "connected" && own && !own.url
              ? gt`Getting an address for this computer…`
              : null
          }
          control={
            <Switch
              aria-label={gt`Let my other computers use this one`}
              checked={state.reachable}
              disabled={busy}
              onCheckedChange={(reachable) =>
                void run((account) => account.setReachable(reachable))
              }
            />
          }
        />
      )}
      {state.devices
        .filter((device) => device.id !== state.own)
        .map((device) => (
          <DeviceRow
            key={device.id}
            device={device}
            ownName={own?.name}
            current={state.status === "connected"}
            onChanged={() => void run(async () => undefined)}
          />
        ))}
    </SettingsSection>
  );
}

function DeviceRow({
  device,
  ownName,
  current,
  onChanged,
}: {
  readonly device: DesktopAccountDevice;
  readonly ownName: string | undefined;
  /** False while the account server cannot be reached, and the list is an old one. */
  readonly current: boolean;
  readonly onChanged: () => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const { environments } = useEnvironments();
  const pair = useAtomCommand(connectPairing, { reportFailure: false });
  const removeSaved = useAtomCommand(environmentCatalog.remove, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const saved = environments.find(
    (environment) => environment.environmentId === device.environmentId,
  );
  // It uses the computers, and is not used itself.
  const isPhone = device.os.startsWith("iOS");
  const inUse = saved !== undefined && saved.connection.phase !== "error";

  const change = async (title: string, action: (account: Account) => Promise<string | null>) => {
    setBusy(true);
    const problem = await failureOf(() => action(window.desktopBridge!.account!), m);
    setBusy(false);
    onChanged();
    if (problem !== null) toastManager.add({ type: "error", title, description: problem });
  };

  const connect = () =>
    change(gt`Could not connect to ${{ computer: device.name }}`, async (account) => {
      const { url, code } = await account.connect(device.id);
      // What was saved of it no longer works, and may be at another address.
      if (saved) await removeSaved(saved.environmentId);
      const result = await pair({
        host: url,
        pairingCode: code,
        ...(ownName ? { clientLabel: ownName } : {}),
      });
      return result._tag === "Success" || isAtomCommandInterrupted(result)
        ? null
        : atomCommandFailureMessage(result, await getMessages());
    });
  const approve = () =>
    change(gt`Could not answer the device`, async (account) => {
      await account.approve(device.id);
      return null;
    });
  const remove = async () => {
    const confirmed =
      device.waiting !== null ||
      (await requestConfirmDialog(
        gt`Remove ${{ computer: device.name }} from your account?
It is signed out, and can no longer use your other computers through the account.`,
        { variant: "destructive" },
      ));
    if (!confirmed) return;
    await change(gt`Could not remove ${{ device: device.name }}`, async (account) => {
      await account.remove(device.id);
      return null;
    });
  };

  if (device.waiting !== null) {
    return (
      <SettingsRow
        title={device.name}
        description={gt`Waits for your approval. Approve only if it shows the number ${{ code: device.waiting }}.`}
        control={
          <>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => void remove()}>
              <T>Refuse</T>
            </Button>
            <Button size="sm" disabled={busy} onClick={() => void approve()}>
              <T>Approve</T>
            </Button>
          </>
        }
      />
    );
  }
  return (
    <SettingsRow
      title={device.name}
      description={device.os}
      status={
        isPhone
          ? null
          : !current || !device.online
          ? gt`Offline`
          : inUse
            ? gt`In this window`
            : device.url
              ? gt`Online`
              : gt`Online, but it does not let other computers use it`
      }
      control={
        <>
          {inUse || !device.url ? null : (
            <Button
              size="xs"
              disabled={busy || !current || !device.online}
              onClick={() => void connect()}
            >
              {busy ? gt`Connecting…` : gt`Connect`}
            </Button>
          )}
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={busy || !current}
            aria-label={gt`Remove ${{ device: device.name }}`}
            onClick={() => void remove()}
          >
            <T>Remove</T>
          </Button>
        </>
      }
    />
  );
}
