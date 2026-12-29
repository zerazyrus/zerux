import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import { List, ListTree, Search, X } from "lucide-react";
import type { ReactNode } from "react";

import { OpenGitGraphButton } from "../git-graph/open-git-graph-button";
import { Button } from "~/components/ui/button";
import { InputGroup, InputGroupAddon, InputGroupInput } from "~/components/ui/input-group";
import { RefreshIcon } from "~/components/ui/refresh-icon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

export type ChangesView = "list" | "tree";

function HeaderButton({
  label,
  onClick,
  children,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button variant="ghost-muted" size="icon-xs" aria-label={label} onClick={onClick} />
        }
      >
        {children}
      </TooltipTrigger>
      <TooltipPopup side="bottom">{label}</TooltipPopup>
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
    <InputGroup>
      <InputGroupInput
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the row appears because the user asked to type in it
        autoFocus
        type="text"
        size="sm"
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
      />
      <InputGroupAddon>
        <Search />
      </InputGroupAddon>
      <InputGroupAddon align="inline-end">
        <Button
          variant="ghost-muted"
          size="icon-xs"
          aria-label={clearLabel}
          title={clearLabel}
          onClick={() => {
            onFilterChange("");
            onClose();
          }}
        >
          <X />
        </Button>
      </InputGroupAddon>
    </InputGroup>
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
    <div className="sticky top-0 z-10 flex min-h-10 shrink-0 items-center bg-background px-2">
      {filtering ? (
        <FilterRow
          filter={filter}
          onFilterChange={onFilterChange}
          onClose={() => onFilteringChange(false)}
        />
      ) : (
        <>
          <span className="min-w-0 truncate pl-1 text-sm font-medium text-foreground">
            {gt`Uncommitted`}
            {count > 0 ? (
              <span className="text-xs font-normal text-muted-foreground tabular-nums">
                {" "}
                {count}
              </span>
            ) : null}
          </span>
          <div className="ml-auto flex shrink-0 items-center gap-0.5">
            <span className="relative inline-flex">
              <HeaderButton
                label={filter.trim() ? gt`Filter: ${{ filter }}` : gt`Filter files by name`}
                onClick={() => onFilteringChange(true)}
              >
                <Search />
              </HeaderButton>
              {filter.trim() ? (
                <span className="pointer-events-none absolute top-0.5 right-0.5 size-1.5 rounded-full bg-primary" />
              ) : null}
            </span>
            <OpenGitGraphButton threadRef={threadRef} />
            <HeaderButton label={gt`Refresh`} onClick={onRefresh}>
              <RefreshIcon refreshing={refreshing} />
            </HeaderButton>
            <HeaderButton
              label={view === "tree" ? gt`View as list` : gt`View as tree`}
              onClick={() => onViewChange(view === "tree" ? "list" : "tree")}
            >
              {view === "tree" ? <List /> : <ListTree />}
            </HeaderButton>
          </div>
        </>
      )}
    </div>
  );
}
