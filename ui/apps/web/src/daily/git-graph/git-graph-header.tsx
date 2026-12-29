import { useGT } from "gt-react";
import { Check } from "lucide-react";
import { useState, type PointerEvent, type ReactNode } from "react";

import { cn } from "~/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "../ui/menus";
import { GIT_GRAPH_COLUMNS, type GitGraphColumn, type GitGraphColumns } from "./git-graph-columns";

const KEY_STEP = 16;

function HeaderCell({ children }: { children: ReactNode }) {
  return (
    <span className="relative flex h-full min-w-0 items-center justify-center border-l border-border px-1 first:border-l-0">
      {children}
    </span>
  );
}

/** Drags the left edge of a column, which grows to the left at the description's cost. */
function ResizeHandle({
  label,
  width,
  onResize,
}: {
  label: string;
  width: number;
  onResize: (width: number) => void;
}) {
  const [drag, setDrag] = useState<{ x: number; width: number } | null>(null);
  const onPointerDown = (event: PointerEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    setDrag({ x: event.clientX, width });
  };
  return (
    <span
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={width}
      className={cn(
        "absolute inset-y-0 -left-[5px] z-10 w-[9px] cursor-col-resize touch-none outline-none after:absolute after:inset-y-0 after:left-1 after:w-px hover:after:bg-ring focus-visible:after:bg-ring",
        drag && "after:bg-ring",
      )}
      onPointerDown={onPointerDown}
      onPointerMove={(event) => drag && onResize(drag.width + drag.x - event.clientX)}
      onPointerUp={() => setDrag(null)}
      onPointerCancel={() => setDrag(null)}
      onKeyDown={(event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        onResize(width + (event.key === "ArrowLeft" ? KEY_STEP : -KEY_STEP));
      }}
    />
  );
}

export function GitGraphHeader({ columns }: { columns: GitGraphColumns }) {
  const gt = useGT();
  const labels: Record<GitGraphColumn, string> = {
    date: gt({ context: "column of commit dates" })`Date`,
    author: gt({ context: "column of commit authors" })`Author`,
    commit: gt({ context: "a git commit" })`Commit`,
  };
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          className="grid h-8 shrink-0 items-center gap-x-2 border-b border-border pr-2 text-[12px] font-medium text-muted-foreground"
          style={{ gridTemplateColumns: "var(--git-graph-columns)" }}
        >
          <HeaderCell>
            <span className="truncate">{gt({
              context: "column with the commit graph",
            })`Graph`}</span>
          </HeaderCell>
          <HeaderCell>
            <span className="truncate">{gt`Description`}</span>
          </HeaderCell>
          {columns.visible.map((column) => (
            <HeaderCell key={column}>
              <ResizeHandle
                label={gt`Resize the ${{ column: labels[column] }} column`}
                width={columns.widthOf(column)}
                onResize={(width) => columns.setWidth(column, width)}
              />
              <span className="truncate">{labels[column]}</span>
            </HeaderCell>
          ))}
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-48">
        {GIT_GRAPH_COLUMNS.map((column) => (
          <ContextMenuItem key={column} onSelect={() => columns.toggle(column)}>
            <Check className={cn("size-3.5", !columns.visible.includes(column) && "invisible")} />
            {labels[column]}
          </ContextMenuItem>
        ))}
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={columns.reset}>
          <span className="size-3.5" />
          {gt`Reset columns`}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
