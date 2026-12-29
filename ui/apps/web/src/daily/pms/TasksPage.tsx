import { useNavigate } from "@tanstack/react-router";
import { Loader2, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";

import { SidebarInset } from "~/components/ui/sidebar";
import { isElectron } from "~/env";
import { cn } from "~/lib/utils";
import { COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS } from "~/workspaceTitlebar";
import { Button } from "../ui/button";
import { CloudGoIcon } from "./CloudGoIcon";
import { translate } from "./pms-i18n";
import { PmsItemDrawer } from "./pms-item-drawer";
import { PmsItemList } from "./pms-item-list";
import { pmsFormatHours, usePmsStore } from "./pms-store";
import type { PmsItem } from "./pms-types";

function NotConnected() {
  const navigate = useNavigate();
  const status = usePmsStore((s) => s.status);
  const failed = status?.state === "error";
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 text-center text-muted-foreground">
      <CloudGoIcon className="size-8 opacity-50" />
      <p className="text-sm">
        {failed
          ? translate("connectionError", "Cannot reach PMS")
          : translate("notConnected", "PMS is not connected")}
      </p>
      {failed ? <p className="text-xs break-words">{status.message}</p> : null}
      <Button
        size="sm"
        variant="outline"
        onClick={() => void navigate({ to: "/settings/integrations" })}
      >
        {translate("openSettings", "Connect in Settings")}
      </Button>
    </div>
  );
}

function Work() {
  const todayHours = usePmsStore((s) => s.todayHours);
  const refreshTodayHours = usePmsStore((s) => s.refreshTodayHours);
  const [openItem, setOpenItem] = useState<PmsItem | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads today's logged hours from PMS once the page shows
  useEffect(() => {
    void refreshTodayHours().catch(() => undefined);
  }, [refreshTodayHours]);

  const reload = () => {
    setReloadKey((key) => key + 1);
    void refreshTodayHours().catch(() => undefined);
  };

  return (
    <div className="mt-1 flex min-h-0 flex-1 overflow-hidden rounded-md border border-border/50 bg-muted/30 shadow-sm">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <PmsItemList
          onOpen={setOpenItem}
          reloadKey={reloadKey}
          trailing={
            <>
              {todayHours === null ? null : (
                <span
                  className={cn(
                    "rounded-md border px-2 py-0.5 text-xs tabular-nums",
                    todayHours >= 7.5
                      ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                      : "border-border/60 text-foreground",
                  )}
                  title={translate("todayHint", "Hours logged today")}
                >
                  {translate("today", "Today {{hours}} / 7h30", {
                    hours: pmsFormatHours(todayHours),
                  })}
                </span>
              )}
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={translate("refresh", "Refresh")}
                onClick={reload}
              >
                <RefreshCw className="size-4" />
              </Button>
            </>
          }
        />
      </div>
      <PmsItemDrawer item={openItem} onClose={() => setOpenItem(null)} onChanged={reload} />
    </div>
  );
}

/** The user's tickets and tasks in CloudGO PMS. */
export function TasksPage() {
  const status = usePmsStore((s) => s.status);
  const loadStatus = usePmsStore((s) => s.loadStatus);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the PMS account from the server once the page shows
  useEffect(() => {
    if (!status) void loadStatus();
  }, [status, loadStatus]);

  return (
    <SidebarInset className="h-dvh overflow-hidden bg-background text-foreground">
      <header
        className={cn(
          "flex h-(--workspace-topbar-height) min-h-(--workspace-topbar-height) shrink-0 items-center gap-2 px-5 text-sm font-medium md:px-8",
          isElectron && "drag-region",
          COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS,
        )}
      >
        <CloudGoIcon className="size-4 shrink-0" />
        <span>{translate("title", "CloudGO PMS")}</span>
        {status?.state === "connected" ? (
          <span className="truncate text-xs font-normal text-muted-foreground">
            {status.userName} · {status.baseUrl.replace(/^https?:\/\//, "")}
          </span>
        ) : null}
      </header>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col px-5 pb-4 md:px-8 md:pb-5">
        {!status ? (
          <div className="flex flex-1 items-center justify-center">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        ) : status.state === "connected" ? (
          <Work />
        ) : (
          <NotConnected />
        )}
      </div>
    </SidebarInset>
  );
}
