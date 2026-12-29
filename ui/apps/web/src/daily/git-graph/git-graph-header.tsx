import { useGT } from "gt-react";
import { useState, type PointerEvent, type ReactNode } from "react";

import { MenuCheckboxItem } from "~/components/ui/menu";
import { cn } from "~/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "../context-menu";
import { GIT_GRAPH_COLUMNS, type GitGraphColumn, type GitGraphColumns } from "./git-graph-columns";

const KEY_STEP = 16;

function HeaderCell({ children }: { children: ReactNode }) {
  return <span className="relative flex h-full min-w-0 items-center first:pl-3">{children}</span>;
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
        // Fills the gap between two columns, with a line in its middle.
        "absolute inset-y-0 -left-2 z-10 w-2 cursor-col-resize touch-none outline-none after:absolute after:inset-y-2 after:left-1 after:w-px after:bg-border/60 hover:after:bg-ring focus-visible:after:bg-ring",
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
      <ContextMenuTrigger
        render={
          <div
            className="grid h-8 shrink-0 items-center gap-x-2 border-b border-border/60 pr-2 text-xs text-muted-foreground"
            style={{ gridTemplateColumns: "var(--git-graph-columns)" }}
          />
        }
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
      </ContextMenuTrigger>
      <ContextMenuContent className="w-48">
        {GIT_GRAPH_COLUMNS.map((column) => (
          <MenuCheckboxItem
            key={column}
            closeOnClick
            checked={columns.visible.includes(column)}
            onCheckedChange={() => columns.toggle(column)}
          >
            {labels[column]}
          </MenuCheckboxItem>
        ))}
        <ContextMenuSeparator />
        <ContextMenuItem inset onClick={columns.reset}>
          {gt`Reset columns`}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
