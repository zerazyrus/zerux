import type { DesktopAccountDevice, DesktopAccountState } from "@zerux/contracts/ipc";
import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { msg, T, useGT, useMessages, Var } from "gt-react";
import {
  CloudIcon,
  ServerIcon,
  SmartphoneIcon,
  UserRoundIcon,
  type LucideIcon,
} from "lucide-react";
import { type ReactNode, useState } from "react";
import { Button } from "~/components/ui/button";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "~/components/ui/collapsible";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/dialog";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "~/components/ui/empty";
import { toastManager } from "~/components/ui/toast";
import { useFormattingLocale } from "~/i18n/I18nProvider";
import { cn } from "~/lib/utils";
import { isPhone, isSignedIn, signOut, useAccount } from "./account";
import { AccountAvatar } from "./ConnectSidebarFooter";
import {
  type AccountPage,
  closeConnectDialog,
  openAccount,
  useConnectDialog,
} from "./connectDialogs";

const PAGES: ReadonlyArray<{
  readonly page: AccountPage;
  readonly label: string;
  readonly icon: LucideIcon;
}> = [
  { page: "profile", label: msg("Profile"), icon: UserRoundIcon },
  { page: "connect", label: msg("Zerux Connect"), icon: CloudIcon },
  { page: "mobile", label: msg("Mobile clients"), icon: SmartphoneIcon },
];

export function AccountDialog() {
  const gt = useGT();
  const m = useMessages();
  const account = useAccount();
  const dialog = useConnectDialog();
  const open = dialog?.kind === "account" && isSignedIn(account);
  const page = dialog?.kind === "account" ? dialog.page : "profile";
  if (dialog?.kind === "account" && account !== null && !isSignedIn(account)) closeConnectDialog();

  return (
    <Dialog open={open} onOpenChange={(next) => (next ? undefined : closeConnectDialog())}>
      <DialogPopup className="h-[min(38rem,85dvh)] max-w-3xl">
        <DialogTitle className="sr-only">
          <T>Manage account</T>
        </DialogTitle>
        {account ? (
          <div className="flex min-h-0 flex-1 max-sm:flex-col">
            <nav
              aria-label={gt`Account`}
              className="flex shrink-0 gap-1 bg-muted/32 p-3 sm:w-52 sm:flex-col sm:border-e"
            >
              {PAGES.map(({ page: target, label, icon: Icon }) => (
                <button
                  key={target}
                  type="button"
                  aria-current={page === target ? "page" : undefined}
                  className={cn(
                    "flex items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-sm text-muted-foreground outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                    page === target && "bg-accent font-medium text-foreground",
                  )}
                  onClick={() => openAccount(target)}
                >
                  <Icon aria-hidden className="size-4 shrink-0" />
                  {m(label)}
                </button>
              ))}
            </nav>
            <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-6">
              {page === "profile" ? (
                <ProfilePage account={account} />
              ) : page === "connect" ? (
                <ConnectPage account={account} />
              ) : (
                <MobilePage account={account} />
              )}
            </div>
          </div>
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}

function Page({
  title,
  description,
  children,
}: {
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly children: ReactNode;
}) {
  return (
    <div className="w-full min-w-0">
      <header className="pb-4 sm:pr-8">
        <h2 className="text-base leading-6 font-semibold">{title}</h2>
        {description ? (
          <p className="mt-1 max-w-[34rem] text-xs leading-4.5 text-muted-foreground">
            {description}
          </p>
        ) : null}
      </header>
      {children}
    </div>
  );
}

function ProfilePage({ account }: { readonly account: DesktopAccountState }) {
  const gt = useGT();
  return (
    <Page title={gt`Profile`}>
      <div className="flex items-center gap-3 border-t py-4">
        <AccountAvatar email={account.email} className="size-9 text-sm" />
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-medium">{account.email ?? gt`Connecting…`}</p>
          <p className="truncate text-xs text-muted-foreground">
            {account.server.replace(/^https:\/\/|\/$/g, "")}
          </p>
        </div>
        <Button size="sm" variant="outline" onClick={() => void signOut()}>
          <T>Sign out</T>
        </Button>
      </div>
      {account.problem ? (
        <p className="text-xs text-destructive-foreground" role="alert">
          {account.problem}
        </p>
      ) : null}
    </Page>
  );
}

function DeviceRow({
  device,
  own,
  detail,
}: {
  readonly device: DesktopAccountDevice;
  readonly own: boolean;
  readonly detail: string;
}) {
  const gt = useGT();
  const m = useMessages();
  const locale = useFormattingLocale();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const Icon = isPhone(device) ? SmartphoneIcon : ServerIcon;
  const linkedAt = new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(device.linkedAt);

  const deregister = async () => {
    const account = window.desktopBridge?.account;
    if (!account) return;
    setBusy(true);
    const problem = await account.remove(device.id).then(
      () => null,
      (error: unknown) => thrownErrorMessage(error, m) ?? String(error),
    );
    setBusy(false);
    setConfirming(false);
    toastManager.add(
      problem === null
        ? {
            type: "success",
            title: gt`Device deregistered`,
            description: gt`Zerux Connect access was revoked.`,
          }
        : { type: "error", title: gt`Could not deregister the device`, description: problem },
    );
  };

  return (
    <li className="border-t py-4 first:border-t-0">
      <div className="flex items-start gap-3">
        <div
          aria-hidden
          className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-muted/32 text-muted-foreground"
        >
          <Icon className="size-4" />
        </div>
        <Collapsible className="min-w-0 flex-1" open={confirming} onOpenChange={setConfirming}>
          <div className="flex items-start gap-4">
            <div className="min-w-0 flex-1">
              <h3 className="truncate text-sm leading-4.5 font-medium">
                {device.name}
                {own ? (
                  <span className="ms-1.5 rounded-md border border-border/50 bg-muted/50 px-1 py-0.5 text-3xs text-muted-foreground/80">
                    <T>This device</T>
                  </span>
                ) : null}
              </h3>
              <p className="mt-1 text-xs leading-4.5 text-muted-foreground">
                {gt`Linked ${{ date: linkedAt }}`} · {detail}
              </p>
            </div>
            <CollapsibleTrigger
              render={
                <Button size="sm" variant="destructive-outline" disabled={busy}>
                  <T>Deregister</T>
                </Button>
              }
            />
          </div>
          <CollapsiblePanel>
            <div className="pt-3">
              <div
                className="rounded-lg border border-input bg-muted/32 px-5 py-4 shadow-xs/5"
                role="group"
                aria-label={gt`Confirm deregistration of ${{ environment: device.name }}`}
              >
                <h4 className="text-sm leading-4.5 font-semibold">
                  <T>Deregister device</T>
                </h4>
                <p className="mt-1 text-xs leading-4.5 text-muted-foreground">
                  <T>
                    “<Var>{device.name}</Var>” will be removed from this account and signed out.
                  </T>
                </p>
                <p className="mt-4 max-w-xl text-xs leading-4.5 text-muted-foreground">
                  <T>
                    Zerux Connect access will be revoked in both directions. Connections made with a
                    pairing link are not changed.
                  </T>
                </p>
                <div className="mt-4 flex justify-end gap-2">
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => setConfirming(false)}
                  >
                    <T>Cancel</T>
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    disabled={busy}
                    onClick={() => void deregister()}
                  >
                    {busy ? gt`Deregistering…` : gt`Deregister`}
                  </Button>
                </div>
              </div>
            </div>
          </CollapsiblePanel>
        </Collapsible>
      </div>
    </li>
  );
}

function ConnectPage({ account }: { readonly account: DesktopAccountState }) {
  const gt = useGT();
  const computers = account.devices.filter((device) => !isPhone(device));
  return (
    <Page
      title="Zerux Connect"
      description={gt`Environments registered to your account. Connections on this device are managed in Settings.`}
    >
      {account.problem ? (
        <p className="border-t py-3 text-xs text-destructive-foreground" role="alert">
          {account.problem}
        </p>
      ) : null}
      <ul className="border-t">
        {computers.map((device) => (
          <DeviceRow
            key={device.id}
            device={device}
            own={device.id === account.own}
            detail={device.url ? gt`Managed tunnel` : gt`Not published`}
          />
        ))}
      </ul>
    </Page>
  );
}

function MobilePage({ account }: { readonly account: DesktopAccountState }) {
  const gt = useGT();
  const phones = account.devices.filter(isPhone);
  return (
    <Page
      title={gt`Mobile clients`}
      description={gt`Mobile devices that are signed in to your account.`}
    >
      {phones.length > 0 ? (
        <ul className="border-t">
          {phones.map((device) => (
            <DeviceRow key={device.id} device={device} own={false} detail={device.os} />
          ))}
        </ul>
      ) : (
        <div className="border-t">
          <Empty size="compact">
            <EmptyMedia variant="icon">
              <SmartphoneIcon />
            </EmptyMedia>
            <EmptyHeader>
              <EmptyTitle>
                <T>No mobile clients</T>
              </EmptyTitle>
              <EmptyDescription>
                <T>Install Zerux on your phone and sign in to Zerux Connect.</T>
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        </div>
      )}
    </Page>
  );
}
