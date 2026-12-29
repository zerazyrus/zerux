import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import { List, ListTree, RefreshCw, Search, X, type LucideIcon } from "lucide-react";

import { cn } from "~/lib/utils";
import { OpenGitGraphButton } from "../git-graph/open-git-graph-button";
import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";

export type ChangesView = "list" | "tree";

function HeaderButton({
  icon: Icon,
  label,
  onClick,
  spinning = false,
}: {
  icon: LucideIcon;
  label: string;
  onClick: () => void;
  spinning?: boolean;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon-xs"
          className="size-5 text-muted-foreground"
          aria-label={label}
          onClick={onClick}
        >
          <Icon className={cn("size-3.5", spinning && "animate-spin")} />
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={6}>
        {label}
      </TooltipContent>
    </Tooltip>
  );
}

function FilterRow({
  filter,
  onFilterChange,
  onClose,
}: {
  filter: string;
  onFilterChange: (filter: string) => void;
  onClose: () => void;
}) {
  const gt = useGT();
  const placeholder = gt`Filter files…`;
  const clearLabel = gt`Clear and close filter`;
  return (
    <div className="flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-md border border-border bg-background pr-1 pl-2 transition-[border-color,background-color] hover:border-muted-foreground/35 focus-within:border-muted-foreground/60 dark:border-input/70 dark:bg-input/30 dark:hover:border-input dark:focus-within:border-muted-foreground/60">
      <Search className="size-3 shrink-0 text-muted-foreground/80" />
      <input
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the row appears because the user asked to type in it
        autoFocus
        type="text"
        value={filter}
        onFocus={(event) => event.currentTarget.select()}
        onChange={(event) => onFilterChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }}
        placeholder={placeholder}
        aria-label={placeholder}
        className="min-w-0 flex-1 bg-transparent text-xs text-foreground outline-none placeholder:text-muted-foreground/75"
      />
      <Button
        variant="ghost"
        size="icon-xs"
        className="size-5 shrink-0 text-muted-foreground"
        aria-label={clearLabel}
        title={clearLabel}
        onClick={() => {
          onFilterChange("");
          onClose();
        }}
      >
        <X className="size-3" />
      </Button>
    </div>
  );
}

/** Above the files: how many there are, and how they are shown. */
export function ListHeader({
  threadRef,
  count,
  filter,
  onFilterChange,
  filtering,
  onFilteringChange,
  view,
  onViewChange,
  refreshing,
  onRefresh,
}: {
  threadRef: ScopedThreadRef;
  count: number;
  filter: string;
  onFilterChange: (filter: string) => void;
  filtering: boolean;
  onFilteringChange: (filtering: boolean) => void;
  view: ChangesView;
  onViewChange: (view: ChangesView) => void;
  refreshing: boolean;
  onRefresh: () => void;
}) {
  const gt = useGT();
  return (
    <div className="sticky -top-1 z-10 bg-background">
      <div className="flex h-[34px] shrink-0 items-center px-3">
        {filtering ? (
          <FilterRow
            filter={filter}
            onFilterChange={onFilterChange}
            onClose={() => onFilteringChange(false)}
          />
        ) : (
          <>
            <span className="min-w-0 truncate text-xs font-medium text-foreground">
              {gt`Uncommitted`}
              {count > 0 ? (
                <span className="ml-0.5 text-2xs text-muted-foreground tabular-nums"> {count}</span>
              ) : null}
            </span>
            <div className="ml-auto flex shrink-0 items-center gap-0.5">
              <span className="relative inline-flex">
                <HeaderButton
                  icon={Search}
                  label={filter.trim() ? gt`Filter: ${{ filter }}` : gt`Filter files by name`}
                  onClick={() => onFilteringChange(true)}
                />
                {filter.trim() ? (
                  <span className="pointer-events-none absolute top-0.5 right-0.5 size-1.5 rounded-full bg-foreground" />
                ) : null}
              </span>
              <OpenGitGraphButton threadRef={threadRef} className="size-5 text-muted-foreground" />
              <HeaderButton
                icon={RefreshCw}
                label={gt`Refresh`}
                spinning={refreshing}
                onClick={onRefresh}
              />
              <HeaderButton
                icon={view === "tree" ? List : ListTree}
                label={view === "tree" ? gt`View as list` : gt`View as tree`}
                onClick={() => onViewChange(view === "tree" ? "list" : "tree")}
              />
            </div>
          </>
        )}
      </div>
    </div>
  );
}
