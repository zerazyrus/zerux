import { useNavigate } from "@tanstack/react-router";
import { ListTodoIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { AppRouteModal, AppRouteModalClose } from "~/components/AppRouteModal";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "~/components/ui/empty";
import { RefreshIcon } from "~/components/ui/refresh-icon";
import { Spinner } from "~/components/ui/spinner";
import { Toggle, ToggleGroup } from "~/components/ui/toggle-group";
import { useEnvironmentConnected, usePrimaryEnvironmentId } from "~/state/environments";
import { PmsDashboardView } from "./pms-dashboard-view";
import { PmsItemDialog } from "./pms-item-dialog";
import { PmsRecordList } from "./pms-item-list";
import { PmsPicker } from "./pms-picker";
import { PmsReportView } from "./pms-report-view";
import { PMS_ALL_EMPLOYEES, pmsFormatHours, storedChoice, usePmsStore } from "./pms-store";
import { pmsText } from "./pms-text";
import type { PmsItem } from "./pms-types";

const VIEW_KEY = "zerux:pms:listView";
const VIEWS = ["queue", "ticket", "task", "report"] as const;
type View = (typeof VIEWS)[number];
const VIEW_LABELS: Record<View, string> = {
  queue: "My work",
  ticket: "Tickets",
  task: "Tasks",
  report: "Report",
};

function NotConnected() {
  const navigate = useNavigate();
  const status = usePmsStore((s) => s.status);
  const failed = status?.state === "error";
  return (
    <Empty size="compact">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <ListTodoIcon />
        </EmptyMedia>
        <EmptyTitle>
          {failed ? pmsText("Cannot reach PMS") : pmsText("PMS is not connected")}
        </EmptyTitle>
        <EmptyDescription>
          {failed
            ? status.message
            : pmsText("Connect your CloudGO PMS account to see your tickets and tasks here.")}
        </EmptyDescription>
      </EmptyHeader>
      <EmptyContent>
        <Button size="sm" onClick={() => void navigate({ to: "/settings/integrations" })}>
          {pmsText("Open settings")}
        </Button>
      </EmptyContent>
    </Empty>
  );
}

/** Whose work to show, for people who turned on seeing others in Settings. */
function EmployeePicker() {
  const status = usePmsStore((s) => s.status);
  const viewOthers = usePmsStore((s) => s.viewOthers);
  const users = usePmsStore((s) => s.users);
  const loadUsers = usePmsStore((s) => s.loadUsers);
  const viewAs = usePmsStore((s) => s.viewAs);
  const setViewAs = usePmsStore((s) => s.setViewAs);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the employees from PMS once the picker is allowed
  useEffect(() => {
    if (viewOthers) void loadUsers().catch(() => undefined);
  }, [viewOthers, loadUsers]);
  if (!viewOthers || status?.state !== "connected") return null;
  const me = status.userId;
  return (
    <PmsPicker
      value={viewAs || me}
      onChange={(value) => setViewAs(value === me ? "" : value)}
      options={[
        { value: me, label: status.userName },
        { value: PMS_ALL_EMPLOYEES, label: pmsText("All employees") },
        ...(users ?? [])
          .filter((user) => user.id !== me)
          .map((user) => ({ value: user.id, label: user.name })),
      ]}
      ariaLabel={pmsText("Employee")}
      className="w-44"
    />
  );
}

/** The user's tickets and tasks in CloudGO PMS. */
export function TasksPage() {
  const status = usePmsStore((s) => s.status);
  const loadStatus = usePmsStore((s) => s.loadStatus);
  // The server answers only once its connection is up, which a reload of this page gets ahead of.
  const ready = useEnvironmentConnected(usePrimaryEnvironmentId());
  const todayHours = usePmsStore((s) => s.todayHours);
  const refreshTodayHours = usePmsStore((s) => s.refreshTodayHours);
  const [view, setView] = useState<View>(() => storedChoice(VIEW_KEY, VIEWS, "queue"));
  const [openItem, setOpenItem] = useState<PmsItem | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const connected = status?.state === "connected";

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the PMS account from the server once the page shows
  useEffect(() => {
    if (ready && !status) void loadStatus();
  }, [ready, status, loadStatus]);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads today's logged hours from PMS once connected
  useEffect(() => {
    if (connected) void refreshTodayHours().catch(() => undefined);
  }, [connected, refreshTodayHours]);

  const reload = () => {
    setReloadKey((key) => key + 1);
    void refreshTodayHours().catch(() => undefined);
  };

  return (
    <AppRouteModal label={pmsText("Tasks")}>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <header className="flex min-h-12 shrink-0 items-center gap-3 border-b py-2 ps-5 pe-2">
          <h1 className="text-sm font-medium">{pmsText("Tasks")}</h1>
          {connected ? (
            <>
              <ToggleGroup
                aria-label={pmsText("Tasks view")}
                value={[view]}
                onValueChange={([next]) => {
                  const chosen = VIEWS.find((entry) => entry === next);
                  if (!chosen) return;
                  localStorage.setItem(VIEW_KEY, chosen);
                  setView(chosen);
                }}
              >
                {VIEWS.map((entry) => (
                  <Toggle key={entry} value={entry}>
                    {pmsText(VIEW_LABELS[entry])}
                  </Toggle>
                ))}
              </ToggleGroup>
              <div className="ms-auto flex min-w-0 items-center gap-2">
                {todayHours === null ? null : (
                  <Badge
                    variant={todayHours >= 7.5 ? "success" : "secondary"}
                    size="lg"
                    className="tabular-nums"
                    title={pmsText("Hours logged today")}
                  >
                    {pmsText("Today {{hours}} / 7h30", { hours: pmsFormatHours(todayHours) })}
                  </Badge>
                )}
                {/* Reports are always the user's own timesheets. */}
                {view === "report" ? null : <EmployeePicker />}
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={pmsText("Refresh")}
                  onClick={reload}
                >
                  <RefreshIcon size="sm" refreshing={false} />
                </Button>
              </div>
            </>
          ) : null}
          <div className={connected ? undefined : "ms-auto"}>
            <AppRouteModalClose />
          </div>
        </header>
        {!status ? (
          <div className="flex flex-1 items-center justify-center">
            <Spinner size="md" tone="muted" />
          </div>
        ) : !connected ? (
          <NotConnected />
        ) : view === "queue" ? (
          <PmsDashboardView onOpen={setOpenItem} reloadKey={reloadKey} />
        ) : view === "report" ? (
          <PmsReportView />
        ) : (
          <PmsRecordList key={view} kind={view} onOpen={setOpenItem} reloadKey={reloadKey} />
        )}
      </div>
      <PmsItemDialog item={openItem} onClose={() => setOpenItem(null)} onChanged={reload} />
    </AppRouteModal>
  );
}
