import type { AuthPairingCredentialResult, AuthPairingLink } from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import * as DateTime from "effect/DateTime";
import { T, useGT, useMessages } from "gt-react";
import {
  BotIcon,
  CheckIcon,
  GlobeIcon,
  LinkIcon,
  type LucideIcon,
  MonitorIcon,
  PlusIcon,
  QrCodeIcon,
  SmartphoneIcon,
  TabletIcon,
} from "lucide-react";
import { type CSSProperties, useId, useState } from "react";
import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { useNowMinute } from "~/hooks/useNowMinute";
import { useNowSecond } from "~/hooks/useNowSecond";
import { useClientSettings } from "~/hooks/useSettings";
import { cn } from "~/lib/utils";
import { authEnvironment } from "~/state/auth";
import { useAtomCommand } from "~/state/use-atom-command";
import { textDirection } from "~/textDirection";
import { formatDateTimeTimestamp } from "~/timestampFormat";
import { ConnectionStatusDot } from "../ConnectionStatusDot";
import { EnvironmentMachineIcon } from "../EnvironmentMachineIcon";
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
import { Input } from "../ui/input";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { QRCodeSvg } from "../ui/qr-code";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "../ui/table";
import {
  type AccessComputer,
  buildClientRows,
  canRevoke,
  type ClientPlace,
  type ClientRow,
  isLive,
  isOfAccount,
  placeState,
  runsOn,
} from "@zerux/client-runtime/access-clients";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "./itemRows";
import { RevokeDialog, type RevokeRequest } from "./RevokeDialog";
import { SettingsGroup } from "./SettingsGroup";
import { SettingsSection } from "./settingsLayout";
import { reportAccessFailure, WaitingDeviceRow } from "./WaitingDeviceRow";

const CLIENT_ICONS: Record<ClientRow["deviceType"], LucideIcon> = {
  desktop: MonitorIcon,
  mobile: SmartphoneIcon,
  tablet: TabletIcon,
  bot: BotIcon,
  unknown: GlobeIcon,
};

/** Every device and link that opens a computer of this window, one column per computer. */
export function AccessClientsSettings({
  computers,
}: {
  readonly computers: ReadonlyArray<AccessComputer>;
}) {
  const gt = useGT();
  const m = useMessages();
  const revokeOthers = useAtomCommand(authEnvironment.revokeOtherClients, { reportFailure: false });
  const [linkFor, setLinkFor] = useState<EnvironmentId | null>(null);
  /** Only the window that made a code knows it. */
  const [created, setCreated] = useState<AuthPairingCredentialResult | null>(null);
  const [openKey, setOpenKey] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<RevokeRequest | null>(null);

  const rows = buildClientRows(computers, m);
  const opened = rows.find((row) => row.key === openKey);
  const revocable = rows
    .filter((row) => row.kind === "device" || row.kind === "session")
    .flatMap((row) => row.places.filter(canRevoke));
  const targets = computers.filter((computer) =>
    revocable.some((place) => place.computer === computer),
  );
  const linkable = computers.filter((computer) => computer.address !== null);

  const signOutOthers = () => {
    const comesBack = revocable.some(
      (place) => isOfAccount(place) && !place.computer.approvalRequired,
    );
    setRevoking({
      title: gt`Sign out all other clients?`,
      message: gt`Every device but this one is signed out of ${{ computers: targets.map((one) => one.label).join(", ") }}, and open pairing links stop working.`,
      confirm: gt`Sign out all other clients`,
      comesBack,
      approvalOffOn: comesBack && targets.length === 1 ? targets[0]!.environmentId : null,
      revoke: async () => {
        for (const { environmentId } of targets) {
          const result = await revokeOthers({ environmentId, input: null });
          await reportAccessFailure(gt`Could not revoke other clients`, result);
        }
      },
    });
  };

  const createLink = (
    <>
      <PlusIcon aria-hidden className="size-3" />
      <T>Create link</T>
    </>
  );
  return (
    <SettingsSection
      id="authorized-clients"
      title={gt`Clients`}
      description={gt`Every device and browser that can connect, and when each machine last saw it.`}
      headerAction={
        <div className="flex flex-wrap items-center justify-end gap-2">
          {targets.length > 0 ? (
            <Button size="xs" variant="destructive-outline" onClick={signOutOthers}>
              <T>Sign out all other clients</T>
            </Button>
          ) : null}
          {linkable.length === 0 ? (
            <SharedTooltipTrigger
              render={<span className="inline-flex" tabIndex={0} />}
              label={gt`Other devices cannot reach this machine yet. Turn on one of the ways below first.`}
            >
              <Button size="xs" disabled>
                {createLink}
              </Button>
            </SharedTooltipTrigger>
          ) : computers.length === 1 ? (
            <Button size="xs" onClick={() => setLinkFor(computers[0]!.environmentId)}>
              {createLink}
            </Button>
          ) : (
            <Menu>
              <MenuTrigger render={<Button size="xs" />}>{createLink}</MenuTrigger>
              <MenuPopup align="end">
                {linkable.map(({ environmentId, label, machine }) => (
                  <MenuItem key={environmentId} onClick={() => setLinkFor(environmentId)}>
                    <EnvironmentMachineIcon aria-hidden kind={machine} className="size-3.5" />
                    <span dir={textDirection(label)}>{label}</span>
                  </MenuItem>
                ))}
              </MenuPopup>
            </Menu>
          )}
        </div>
      }
    >
      <ClientsTable rows={rows} computers={computers} onOpen={(row) => setOpenKey(row.key)} />
      <CreateLinkDialog
        environmentId={linkFor}
        onClose={() => setLinkFor(null)}
        onCreated={(link) => {
          setCreated(link);
          // Its dialog opens as soon as the computer lists it.
          setOpenKey(`link:${link.id}`);
        }}
      />
      <Dialog open={opened !== undefined} onOpenChange={(open) => open || setOpenKey(null)}>
        <DialogPopup>
          {opened ? <ClientDetails row={opened} created={created} onRevoke={setRevoking} /> : null}
          <RevokeDialog request={opened ? revoking : null} onClose={() => setRevoking(null)} />
        </DialogPopup>
      </Dialog>
      <RevokeDialog request={opened ? null : revoking} onClose={() => setRevoking(null)} />
    </SettingsSection>
  );
}

function ClientsTable({
  rows,
  computers,
  onOpen,
}: {
  readonly rows: ReadonlyArray<ClientRow>;
  readonly computers: ReadonlyArray<AccessComputer>;
  readonly onOpen: (row: ClientRow) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const nowMs = Date.parse(`${useNowMinute()}:00Z`);
  const groups = [
    {
      title: gt`Devices`,
      rows: rows.filter(({ kind }) => kind !== "session" && kind !== "link"),
    },
    { title: gt`Other clients`, rows: rows.filter(({ kind }) => kind === "session") },
    { title: gt`Pairing links`, rows: rows.filter(({ kind }) => kind === "link") },
  ].filter((group) => group.rows.length > 0);

  return (
    <div className="overflow-hidden rounded-[inherit]">
      <Table
        aria-label={gt`Clients`}
        className="min-w-(--table-min-width) table-fixed"
        style={{ "--table-min-width": `calc(12rem + ${computers.length} * 8rem)` } as CSSProperties}
      >
        <colgroup>
          <col className="w-48 sm:w-72" />
          {computers.map(({ environmentId }) => (
            <col key={environmentId} />
          ))}
        </colgroup>
        <TableHeader>
          <TableRow className="hover:bg-transparent">
            <TableHead scope="col" className="px-3 sm:px-4">
              <T>Client</T>
            </TableHead>
            {computers.map(({ environmentId, label, machine }) => (
              <TableHead key={environmentId} scope="col">
                <span className="flex min-w-0 items-center gap-1.5">
                  <EnvironmentMachineIcon
                    aria-hidden
                    kind={machine}
                    className="size-3.5 shrink-0 text-muted-foreground"
                  />
                  <span className="min-w-0 truncate" dir={textDirection(label)} title={label}>
                    {label}
                  </span>
                </span>
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        {groups.map((group, index) => (
          <TableBody key={group.title}>
            {groups.length > 1 ? (
              <tr className={cn("border-b bg-muted/20", index > 0 && "border-t")}>
                <th
                  scope="rowgroup"
                  colSpan={computers.length + 1}
                  className="px-3 py-1.5 text-left font-medium text-muted-foreground sm:px-4"
                >
                  {group.title}
                </th>
              </tr>
            ) : null}
            {group.rows.map((row) => (
              // The name's button is what keyboards and screen readers use; its click lands here.
              <TableRow key={row.key} className="cursor-pointer" onClick={() => onOpen(row)}>
                <TableCell className="px-3 sm:px-4">
                  <ClientName row={row} />
                </TableCell>
                {computers.map((computer) => (
                  <TableCell key={computer.environmentId}>
                    <PlaceState
                      row={row}
                      place={row.places.find((place) => place.computer === computer)}
                      label={(place) => placeState(place, nowMs, m)}
                    />
                  </TableCell>
                ))}
              </TableRow>
            ))}
          </TableBody>
        ))}
      </Table>
    </div>
  );
}

function ClientName({ row }: { readonly row: ClientRow }) {
  const gt = useGT();
  const Icon = row.kind === "link" ? LinkIcon : CLIENT_ICONS[row.deviceType];
  return (
    <span className="flex min-w-0 items-center gap-2.5">
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1">
        <button
          type="button"
          aria-haspopup="dialog"
          className="-mx-1 block max-w-full cursor-pointer truncate rounded-sm px-1 text-left text-sm font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          dir={textDirection(row.name)}
        >
          {row.name}
        </button>
        {row.kind === "self" ? (
          <span className="block text-muted-foreground">
            <T>This device</T>
          </span>
        ) : row.kind === "request" ? (
          <span className="block text-warning-foreground">{gt`Wants access`}</span>
        ) : null}
      </span>
    </span>
  );
}

function PlaceState({
  row,
  place,
  label,
}: {
  readonly row: ClientRow;
  readonly place: ClientPlace | undefined;
  readonly label: (place: ClientPlace) => string;
}) {
  const gt = useGT();
  if (place === undefined)
    return (
      <span className="text-muted-foreground/60">
        <span aria-hidden>–</span>
        <span className="sr-only">{gt`No access`}</span>
      </span>
    );
  if (row.kind === "request")
    return <span className="text-warning-foreground">{gt`Waiting for approval`}</span>;
  if (row.link)
    return (
      <span className="text-muted-foreground">
        <ExpiresIn at={row.link.expiresAt.epochMilliseconds} />
      </span>
    );
  return isLive(place) ? (
    <span className="inline-flex items-center gap-1.5 font-medium">
      <span aria-hidden className="size-1.5 rounded-full bg-success" />
      {label(place)}
    </span>
  ) : (
    <span className="text-muted-foreground">{label(place)}</span>
  );
}

function ClientDetails({
  row,
  created,
  onRevoke,
}: {
  readonly row: ClientRow;
  readonly created: AuthPairingCredentialResult | null;
  readonly onRevoke: (request: RevokeRequest) => void;
}) {
  const gt = useGT();
  const { computer } = row.places[0]!;
  const { address, environmentId } = computer;
  const code = created?.id === row.link?.id ? (created?.credential ?? null) : null;
  return (
    <>
      <DialogHeader>
        <DialogTitle dir={textDirection(row.name)}>{row.name}</DialogTitle>
        <DialogDescription>
          {row.link ? computer.label : gt`What each machine says about this client`}
        </DialogDescription>
      </DialogHeader>
      <DialogPanel>
        <SettingsGroup>
          {row.kind === "request" ? (
            <WaitingDeviceRow environmentId={environmentId} link={row.link!} />
          ) : row.link ? (
            <PairingLinkRow
              environmentId={environmentId}
              link={row.link}
              url={code && address ? `${address.replace(/\/$/, "")}/pair#token=${code}` : null}
              code={code}
            />
          ) : (
            row.places.map((place) => (
              <PlaceRow
                key={place.computer.environmentId}
                name={row.name}
                place={place}
                onRevoke={onRevoke}
              />
            ))
          )}
        </SettingsGroup>
        {row.kind === "self" ? (
          <p className="mt-2 px-3 text-xs text-muted-foreground sm:px-4">
            <T>You can't revoke the device you're using.</T>
          </p>
        ) : null}
      </DialogPanel>
    </>
  );
}

function PlaceRow({
  name,
  place,
  onRevoke,
}: {
  readonly name: string;
  readonly place: ClientPlace;
  readonly onRevoke: (request: RevokeRequest) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);
  const revokeClient = useAtomCommand(authEnvironment.revokeClient, { reportFailure: false });
  const revokeDevice = useAtomCommand(authEnvironment.revokeConnectDevice, {
    reportFailure: false,
  });
  const nowMs = Date.parse(`${useNowMinute()}:00Z`);
  const { computer, session, device } = place;
  const { environmentId, label, machine } = computer;
  const ofAccount = isOfAccount(place);
  const client = session?.client ?? device?.client;
  const since = device?.approvedAt ?? session?.issuedAt;
  const details = [
    client ? runsOn(client) : null,
    client?.ipAddress,
    ofAccount ? "Zerux Connect" : null,
    since
      ? gt`Paired ${{ date: formatDateTimeTimestamp(DateTime.formatIso(since), timestampFormat) }}`
      : null,
  ].filter(Boolean);

  const ask = () =>
    onRevoke({
      title: gt`Revoke ${{ name }}?`,
      message: ofAccount
        ? gt`It is signed out of ${{ computer: label }}.`
        : gt`It is signed out of ${{ computer: label }}, and needs a new pairing link to come back.`,
      confirm: gt`Revoke`,
      comesBack: ofAccount && !computer.approvalRequired,
      approvalOffOn: ofAccount && !computer.approvalRequired ? environmentId : null,
      revoke: async () => {
        const result = device
          ? await revokeDevice({
              environmentId,
              input: { proofKeyThumbprint: device.proofKeyThumbprint },
            })
          : await revokeClient({ environmentId, input: { sessionId: session!.sessionId } });
        await reportAccessFailure(gt`Could not revoke client access`, result);
      },
    });

  return (
    <div className="flex items-center gap-3 px-3 py-3 sm:px-4">
      <EnvironmentMachineIcon
        aria-hidden
        kind={machine}
        className="size-4 shrink-0 text-muted-foreground"
      />
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm font-medium" dir={textDirection(label)}>
          {label}
        </p>
        <p className="wrap-anywhere text-xs text-muted-foreground">{details.join(" · ")}</p>
      </div>
      <span className="shrink-0 text-xs text-muted-foreground">{placeState(place, nowMs, m)}</span>
      {canRevoke(place) ? (
        <Button size="xs" variant="destructive-outline" onClick={ask}>
          <T>Revoke</T>
        </Button>
      ) : null}
    </div>
  );
}

function CreateLinkDialog({
  environmentId,
  onClose,
  onCreated,
}: {
  readonly environmentId: EnvironmentId | null;
  readonly onClose: () => void;
  readonly onCreated: (created: AuthPairingCredentialResult) => void;
}) {
  const gt = useGT();
  const create = useAtomCommand(authEnvironment.createPairingCredential, { reportFailure: false });
  const [label, setLabel] = useState("");
  const [creating, setCreating] = useState(false);

  const submit = async () => {
    if (environmentId === null) return;
    setCreating(true);
    const trimmed = label.trim();
    const result = await create({ environmentId, input: trimmed ? { label: trimmed } : {} });
    setCreating(false);
    if (result._tag === "Success") {
      onCreated(result.value);
      setLabel("");
      onClose();
    }
    await reportAccessFailure(gt`Could not create pairing URL`, result);
  };

  return (
    <Dialog open={environmentId !== null} onOpenChange={(open) => open || onClose()}>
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
            <Button type="button" variant="outline" disabled={creating} onClick={onClose}>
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
