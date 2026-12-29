import { useLocation, useNavigate } from "@tanstack/react-router";
import { useAtomValue } from "@effect/atom-react";
import { useGT } from "gt-react";
import { ListTodoIcon } from "lucide-react";

import { cn } from "~/lib/utils";
import { usePrimaryEnvironmentId } from "~/state/environments";
import { environmentServerConfigsAtom } from "~/state/server";

/** Opens the page of tickets and tasks; absent where the server has none. */
export function SidebarTasksRow() {
  const gt = useGT();
  const navigate = useNavigate();
  const active = useLocation({ select: (location) => location.pathname === "/tasks" });
  const environmentId = usePrimaryEnvironmentId();
  const configs = useAtomValue(environmentServerConfigsAtom);
  if (environmentId === null || configs.get(environmentId)?.dailyTools !== true) return null;
  return (
    <button
      type="button"
      aria-current={active ? "page" : undefined}
      onClick={() => void navigate({ to: "/tasks" })}
      className={cn(
        "flex h-8 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-sm font-medium outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring/70",
        active ? "bg-sidebar-row-hover text-sidebar-foreground" : "text-sidebar-muted-foreground",
      )}
    >
      <ListTodoIcon className="size-4 shrink-0 text-(--sidebar-icon-color)" />
      {gt`Tasks`}
    </button>
  );
}
