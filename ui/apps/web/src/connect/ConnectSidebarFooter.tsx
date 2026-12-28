import { T, useGT } from "gt-react";
import { LogInIcon, LogOutIcon, SettingsIcon } from "lucide-react";

import { Menu, MenuItem, MenuPopup, MenuTrigger } from "~/components/ui/menu";
import { SidebarMenu, SidebarMenuButton, SidebarMenuItem } from "~/components/ui/sidebar";
import { cn } from "~/lib/utils";
import { isSignedIn, signOut, useAccount } from "./account";
import { openAccount, openSignIn } from "./connectDialogs";

export function AccountAvatar({
  email,
  className,
}: {
  readonly email: string | null;
  readonly className?: string;
}) {
  return (
    <span
      aria-hidden
      className={cn(
        "flex size-7 shrink-0 items-center justify-center rounded-full bg-primary text-xs font-medium text-primary-foreground uppercase",
        className,
      )}
    >
      {email?.[0] ?? "…"}
    </span>
  );
}

/** Signing in, or the account that is signed in, at the foot of the Settings navigation. */
export function ConnectSidebarFooter() {
  const gt = useGT();
  const account = useAccount();
  if (account === null) return null;
  if (!isSignedIn(account))
    return (
      <SidebarMenu>
        <SidebarMenuItem>
          <SidebarMenuButton onClick={openSignIn}>
            <LogInIcon />
            <span>
              <T>Sign in to Zerux Connect</T>
            </span>
          </SidebarMenuButton>
        </SidebarMenuItem>
      </SidebarMenu>
    );
  return (
    <Menu>
      <MenuTrigger
        aria-label={gt`Account`}
        className="mb-1 self-start rounded-lg p-1 outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <AccountAvatar email={account.email} />
      </MenuTrigger>
      <MenuPopup align="start" side="top" className="min-w-56">
        <div className="flex items-center gap-2.5 px-2 py-2">
          <AccountAvatar email={account.email} />
          <span className="min-w-0 truncate text-sm">{account.email ?? gt`Connecting…`}</span>
        </div>
        <MenuItem onClick={() => openAccount()}>
          <SettingsIcon />
          <T>Manage account</T>
        </MenuItem>
        <MenuItem onClick={() => void signOut()}>
          <LogOutIcon />
          <T>Sign out</T>
        </MenuItem>
      </MenuPopup>
    </Menu>
  );
}
