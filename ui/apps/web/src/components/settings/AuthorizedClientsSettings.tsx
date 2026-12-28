import type {
  AuthClientSession,
  AuthPairingCredentialResult,
  AuthPairingLink,
  EnvironmentId,
} from "@zerux/contracts";
import * as DateTime from "effect/DateTime";
import { part, plural, T, useGT, useMessages } from "gt-react";
import { CheckIcon, PlusIcon, QrCodeIcon } from "lucide-react";
import { useId, useState } from "react";

import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { useNowSecond } from "~/hooks/useNowSecond";
import { useClientSettings } from "~/hooks/useSettings";
import { authEnvironment } from "~/state/auth";
import { useAtomCommand } from "~/state/use-atom-command";
import { formatDateTimeTimestamp } from "~/timestampFormat";
import { ConnectionStatusDot } from "../ConnectionStatusDot";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
  DialogTrigger,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { QRCodeSvg } from "../ui/qr-code";
import { ScrollArea } from "../ui/scroll-area";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { toastManager } from "../ui/toast";
import { reportAccessFailure, WaitingDeviceRow } from "./ConnectDevicesSettings";
import { FoldedSettingsSection } from "./FoldedSettingsSection";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "./itemRows";

/** The window on the computer itself could not sign in again before a restart. */
const canRevoke = (session: AuthClientSession) => !session.current && session.subject !== "desktop";

/** Who may use the computer: its sessions, and the links that would let more in. */
export function AuthorizedClientsSettings({
  environmentId,
  address,
  sessions,
  links,
  requestRevoke,
}: {
  readonly environmentId: EnvironmentId;
  /** Where another device opens the computer; null while nothing outside reaches it. */
  readonly address: string | null;
  readonly sessions: ReadonlyArray<AuthClientSession>;
  readonly links: ReadonlyArray<AuthPairingLink>;
  /** Revokes now, or first asks to turn approval on when a device could sign straight back in. */
  readonly requestRevoke: (title: string, ofAccount: boolean, revoke: () => Promise<void>) => void;
}) {
  const gt = useGT();
  const revokeOthers = useAtomCommand(authEnvironment.revokeOtherClients, { reportFailure: false });
  /** Only the window that made a code knows it. */
  const [created, setCreated] = useState<AuthPairingCredentialResult | null>(null);
  const [revokingOthers, setRevokingOthers] = useState(false);
  const others = sessions.filter(canRevoke);
  const clientCount = gt`${plural(
    { count: sessions.length },
    {
      one: part`${{ count: sessions.length }} client`,
      other: part`${{ count: sessions.length }} clients`,
    },
  )}`;
  const linkCount = gt`${plural(
    { count: links.length },
    {
      one: part`${{ count: links.length }} pairing link`,
      other: part`${{ count: links.length }} pairing links`,
    },
  )}`;

  const revokeAll = async () => {
    setRevokingOthers(true);
    const result = await revokeOthers({ environmentId, input: null });
    setRevokingOthers(false);
    await reportAccessFailure(gt`Could not revoke other clients`, result);
  };

  const linkRow = (link: AuthPairingLink) =>
    link.connectDeviceRequest ? (
      <WaitingDeviceRow key={link.id} environmentId={environmentId} link={link} />
    ) : (
      <PairingLinkRow
        key={link.id}
        environmentId={environmentId}
        link={link}
        url={
          created?.id === link.id && address
            ? `${address.replace(/\/$/, "")}/pair#token=${created.credential}`
            : null
        }
        code={created?.id === link.id ? created.credential : null}
      />
    );
  // A new link has to be seen, and a waiting device answered, without unfolding the section.
  const pressing = links.filter((link) => link.connectDeviceRequest || link.id === created?.id);

  return (
    <FoldedSettingsSection
      id="authorized-clients"
      title={gt`Authorized clients`}
      summary={links.length > 0 ? `${clientCount} · ${linkCount}` : clientCount}
      collapsedContent={pressing.length > 0 ? pressing.map(linkRow) : undefined}
      control={
        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="xs-multiline"
            className="max-w-full"
            variant="destructive-outline"
            disabled={revokingOthers || others.length === 0}
            onClick={() =>
              requestRevoke(
                gt`Revoke all other clients?`,
                others.some((session) => session.subject === "cloud-connect"),
                revokeAll,
              )
            }
          >
            {revokingOthers ? gt`Revoking…` : gt`Revoke others`}
          </Button>
          <CreateLinkButton
            environmentId={environmentId}
            address={address}
            onCreated={setCreated}
          />
        </div>
      }
    >
      <ScrollArea scrollFade chainVerticalScroll className="max-h-[22.5rem]">
        {links.map(linkRow)}
        {sessions.map((session) => (
          <SessionRow
            key={session.sessionId}
            environmentId={environmentId}
            session={session}
            requestRevoke={requestRevoke}
          />
        ))}
      </ScrollArea>
    </FoldedSettingsSection>
  );
}

function CreateLinkButton({
  environmentId,
  address,
  onCreated,
}: {
  readonly environmentId: EnvironmentId;
  readonly address: string | null;
  readonly onCreated: (created: AuthPairingCredentialResult) => void;
}) {
  const gt = useGT();
  const create = useAtomCommand(authEnvironment.createPairingCredential, { reportFailure: false });
  const [open, setOpen] = useState(false);
  const [label, setLabel] = useState("");
  const [creating, setCreating] = useState(false);

  const submit = async () => {
    setCreating(true);
    const trimmed = label.trim();
    const result = await create({ environmentId, input: trimmed ? { label: trimmed } : {} });
    setCreating(false);
    if (result._tag === "Success") {
      onCreated(result.value);
      setOpen(false);
      setLabel("");
      toastManager.add({
        type: "success",
        title: gt`Pairing link created`,
        description: gt`Open it on the other device within 10 minutes. It works once.`,
      });
    }
    await reportAccessFailure(gt`Could not create pairing URL`, result);
  };

  const trigger = (
    <Button
      size="xs-multiline"
      className="max-w-full"
      variant="default"
      disabled={address === null}
    >
      <PlusIcon className="size-3" />
      <T>Create link</T>
    </Button>
  );
  if (address === null)
    return (
      <SharedTooltipTrigger
        render={<span className="inline-flex" tabIndex={0} />}
        label={gt`Other devices cannot reach this machine yet. Turn on one of the ways above first.`}
      >
        {trigger}
      </SharedTooltipTrigger>
    );
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger render={trigger} />
      <DialogPopup className="max-w-md">
        <form
          className="contents"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <DialogHeader>
            <DialogTitle>
              <T>Create pairing link</T>
            </DialogTitle>
            <DialogDescription>
              <T>
                Generate a one-time link that another device can use to pair with this machine as an
                authorized client. It can do everything you can do here, terminals included.
              </T>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <label className="block">
              <span className="mb-1.5 block text-xs font-medium text-foreground">
                <T>Client label (optional)</T>
              </span>
              <Input
                autoFocus
                dir="auto"
                disabled={creating}
                placeholder={gt`e.g. Living room iPad`}
                value={label}
                onChange={(event) => setLabel(event.target.value)}
              />
            </label>
          </DialogPanel>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              disabled={creating}
              onClick={() => setOpen(false)}
            >
              <T>Cancel</T>
            </Button>
            <Button type="submit" disabled={creating}>
              {creating ? gt`Creating…` : gt`Create link`}
            </Button>
          </DialogFooter>
        </form>
      </DialogPopup>
    </Dialog>
  );
}

function ExpiresIn({ at }: { readonly at: number }) {
  const gt = useGT();
  const seconds = Math.max(0, Math.floor((at - useNowSecond()) / 1000));
  const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  return seconds === 0 ? gt`Expired` : gt`Expires in ${{ duration: time }}`;
}

function PairingLinkRow({
  environmentId,
  link,
  url,
  code,
}: {
  readonly environmentId: EnvironmentId;
  readonly link: AuthPairingLink;
  readonly url: string | null;
  readonly code: string | null;
}) {
  const gt = useGT();
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);
  const revoke = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const { copyToClipboard: copyUrl, isCopied: urlCopied } = useCopyToClipboard();
  const { copyToClipboard: copyCode, isCopied: codeCopied } = useCopyToClipboard();
  const [shareOpen, setShareOpen] = useState(true);
  const [revoking, setRevoking] = useState(false);
  const panelId = useId();
  const time = (at: DateTime.Utc) =>
    formatDateTimeTimestamp(DateTime.formatIso(at), timestampFormat);

  const remove = async () => {
    setRevoking(true);
    const result = await revoke({ environmentId, input: { id: link.id } });
    setRevoking(false);
    await reportAccessFailure(gt`Could not revoke pairing link`, result);
  };

  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className={ITEM_ROW_INNER_CLASSNAME}>
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex min-h-5 items-center gap-1.5">
            <ConnectionStatusDot
              tooltipText={gt`Link created at ${{ time: time(link.createdAt) }}`}
              dotClassName="bg-warning"
            />
            <h3 className="text-sm font-medium text-foreground">
              {link.label ?? gt`Pairing link`}
            </h3>
          </div>
          <p className="text-xs text-muted-foreground">
            <SharedTooltipTrigger render={<span />} label={time(link.expiresAt)}>
              <ExpiresIn at={link.expiresAt.epochMilliseconds} />
            </SharedTooltipTrigger>
          </p>
          {url ? null : (
            <p className="text-2xs text-muted-foreground/70">
              <T>Create a new link to share from this client.</T>
            </p>
          )}
        </div>
        <div className="flex w-full shrink-0 items-center gap-2 sm:w-auto sm:justify-end">
          {url ? (
            <Button
              size="xs"
              variant="outline"
              aria-expanded={shareOpen}
              aria-controls={panelId}
              onClick={() => setShareOpen((open) => !open)}
            >
              <QrCodeIcon aria-hidden />
              <T>Share</T>
            </Button>
          ) : null}
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={revoking}
            onClick={() => void remove()}
          >
            {revoking ? gt`Revoking…` : gt`Revoke`}
          </Button>
        </div>
      </div>
      {url && code && shareOpen ? (
        <div
          id={panelId}
          className="mt-3 flex flex-col gap-4 border-t border-border/50 pt-3 sm:flex-row sm:items-start sm:justify-between"
        >
          <div className="min-w-0 flex-1 space-y-3">
            <div className="flex items-center gap-2 rounded-lg border border-border/60 bg-muted/30 px-2.5 py-1.5">
              <SharedTooltipTrigger
                render={
                  <code className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground" />
                }
                label={url}
              >
                {url}
              </SharedTooltipTrigger>
              <Button size="xs" variant="ghost" className="shrink-0" onClick={() => copyUrl(url)}>
                {urlCopied ? <CheckIcon aria-hidden /> : null}
                {urlCopied ? gt`Copied` : gt`Copy link`}
              </Button>
            </div>
            <div className="flex items-center gap-2">
              <code className="select-text font-mono text-sm">{code}</code>
              <Button size="xs" variant="ghost" onClick={() => copyCode(code)}>
                {codeCopied ? <CheckIcon aria-hidden /> : null}
                {codeCopied ? gt`Copied` : gt`Copy code only`}
              </Button>
            </div>
          </div>
          <div className="w-fit shrink-0 self-center rounded-xl bg-white p-3 sm:self-start">
            <QRCodeSvg
              value={url}
              size={168}
              level="M"
              marginSize={1}
              title={gt`Pairing link. Scan to open on another device`}
            />
          </div>
        </div>
      ) : null}
    </div>
  );
}

function SessionRow({
  environmentId,
  session,
  requestRevoke,
}: {
  readonly environmentId: EnvironmentId;
  readonly session: AuthClientSession;
  readonly requestRevoke: (title: string, ofAccount: boolean, revoke: () => Promise<void>) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);
  const revoke = useAtomCommand(authEnvironment.revokeClient, { reportFailure: false });
  const [revoking, setRevoking] = useState(false);
  const live = session.current || session.connected;
  const status = live
    ? gt`Connected`
    : session.lastConnectedAt
      ? gt`Last connected at ${{ time: formatDateTimeTimestamp(DateTime.formatIso(session.lastConnectedAt), timestampFormat) }}`
      : gt`Not connected yet.`;
  const { client } = session;
  const runsOn = [client.os, client.browser].filter(Boolean).join(" · ");
  const label = client.label ?? (runsOn || m("Zerux"));
  const details = [
    client.label ? runsOn : null,
    client.ipAddress,
    session.subject === "cloud-connect" ? "Zerux Connect" : null,
    status,
  ].filter(Boolean);

  const remove = async () => {
    setRevoking(true);
    const result = await revoke({ environmentId, input: { sessionId: session.sessionId } });
    setRevoking(false);
    await reportAccessFailure(gt`Could not revoke client access`, result);
  };

  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className={ITEM_ROW_INNER_CLASSNAME}>
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex min-h-5 items-center gap-1.5">
            <ConnectionStatusDot
              tooltipText={status}
              dotClassName={live ? "bg-success" : "bg-muted-foreground/30"}
            />
            <h3 className="text-sm font-medium text-foreground">{label}</h3>
            {session.current ? (
              <span className="rounded-md border border-border/50 bg-muted/50 px-1 py-0.5 text-3xs text-muted-foreground/80">
                <T>This device</T>
              </span>
            ) : null}
          </div>
          <p className="text-xs text-muted-foreground">{details.join(" · ")}</p>
        </div>
        {canRevoke(session) && (
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={revoking}
            onClick={() =>
              requestRevoke(
                gt`Revoke ${{ name: label }}?`,
                session.subject === "cloud-connect",
                remove,
              )
            }
          >
            {revoking ? gt`Revoking…` : gt`Revoke`}
          </Button>
        )}
      </div>
    </div>
  );
}
