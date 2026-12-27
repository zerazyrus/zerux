import type { DesktopOwnServerState } from "@zerux/contracts";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { T, useGT, useMessages } from "gt-react";
import { useEffect, useEffectEvent, useState } from "react";

import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Switch } from "../ui/switch";
import { SettingsRow } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const GUIDE_URL = "https://github.com/zerazyrus/zerux/blob/main/docs/own-server.md";
const REFRESH_MS = 2_000;

export function OwnServerSettings({
  state,
  onChange,
}: {
  readonly state: DesktopOwnServerState | null;
  readonly onChange: (state: DesktopOwnServerState) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const searchableSetting = useSearchableSetting();
  const { copyToClipboard, isCopied } = useCopyToClipboard();
  const [edited, setEdited] = useState<{ domain?: string; address?: string }>({});
  const [switching, setSwitching] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);

  const refresh = useEffectEvent(() => {
    if (switching) return;
    void window.desktopBridge?.ownServer?.getState().then(onChange, (error: unknown) => {
      setRefused(thrownErrorMessage(error, m) ?? String(error));
    });
  });
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- follows the tunnel, which the desktop shell only tells about when asked
  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, REFRESH_MS);
    return () => clearInterval(timer);
  }, []);

  const enabled = state?.enabled ?? false;
  const domain = edited.domain ?? state?.domain ?? "";
  const address = edited.address ?? state?.address ?? "";
  const install = `echo 'restrict,port-forwarding ${state?.publicKey ?? ""}' | sudo tee -a /var/lib/zerux/.ssh/authorized_keys`;

  const change = (next: boolean) => {
    setSwitching(true);
    setRefused(null);
    void window
      .desktopBridge!.ownServer!.set({ enabled: next, domain, address })
      .then(
        (changed) => {
          setEdited({});
          onChange(changed);
        },
        (error: unknown) => setRefused(thrownErrorMessage(error, m) ?? String(error)),
      )
      .finally(() => setSwitching(false));
  };

  const problem = refused ?? state?.problem ?? null;
  const status =
    state?.status === "connected"
      ? gt`Connected: https://${{ domain: state.domain }}`
      : state?.status === "connecting"
        ? gt`Connecting…`
        : null;

  return (
    <SettingsRow
      {...searchableSetting("devices-own-server")}
      description={gt`Reach Zerux at your own domain, with nothing to install on the other device. Zerux keeps an SSH tunnel to your server open. Whoever controls that server could control this computer through it, so use only one you trust.`}
      status={
        <>
          {status}
          {problem ? (
            <span className="block text-destructive-foreground" role="alert">
              {problem}
            </span>
          ) : null}
        </>
      }
      control={
        <Switch
          aria-label={gt`Access through your own server`}
          checked={enabled}
          disabled={state === null || switching}
          onCheckedChange={change}
        />
      }
    >
      <div className="mt-3 grid gap-3 sm:grid-cols-2">
        <label className="space-y-1 text-xs text-muted-foreground">
          <T>Domain</T>
          <Input
            size="sm"
            autoCapitalize="none"
            autoCorrect="off"
            disabled={enabled || switching}
            placeholder="zerux.example.com"
            spellCheck={false}
            value={domain}
            onChange={(event) => {
              const value = event.currentTarget.value;
              setEdited((current) => ({ ...current, domain: value }));
            }}
          />
        </label>
        <label className="space-y-1 text-xs text-muted-foreground">
          <T>SSH address</T>
          <Input
            size="sm"
            autoCapitalize="none"
            autoCorrect="off"
            disabled={enabled || switching}
            placeholder="zerux@example.com"
            spellCheck={false}
            value={address}
            onChange={(event) => {
              const value = event.currentTarget.value;
              setEdited((current) => ({ ...current, address: value }));
            }}
          />
        </label>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2 pb-1">
        <Button
          size="xs"
          variant="outline"
          disabled={state === null}
          onClick={() => copyToClipboard(install)}
        >
          {isCopied ? gt`Copied` : gt`Copy key command`}
        </Button>
        <Button
          size="xs"
          variant="ghost"
          render={<a href={GUIDE_URL} rel="noreferrer" target="_blank" />}
        >
          <T>Setup guide</T>
        </Button>
        <span className="text-xs text-muted-foreground">
          <T>Run the command on the server once, so it accepts this computer.</T>
        </span>
      </div>
    </SettingsRow>
  );
}
