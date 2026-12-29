import { useGT } from "gt-react";
import {
  Check,
  ChevronDown,
  Copy,
  ExternalLink,
  Eye,
  FileText,
  Minus,
  Plus,
  Trash,
  TriangleAlert,
  Undo2,
} from "lucide-react";
import type { MouseEvent, ReactNode } from "react";

import { PierreEntryIcon } from "~/components/chat/PierreEntryIcon";
import { useTheme } from "~/hooks/useTheme";
import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "../ui/menus";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";
import {
  fileName,
  folderOf,
  STATUS_COLORS,
  STATUS_LETTERS,
  type ChangeArea,
  type ChangeEntry,
} from "./change-entries";
import { DiffLineCounts } from "./DiffLineCounts";
import { ActionButton } from "./icon-button";

const ROW_ACTIONS_CLASS =
  "absolute right-0 top-0 bottom-0 flex shrink-0 items-center gap-1.5 bg-accent pr-3 pl-2 opacity-0 pointer-events-none transition-opacity group-hover:opacity-100 group-hover:pointer-events-auto focus-within:opacity-100 focus-within:pointer-events-auto [@media(hover:none)]:opacity-100 [@media(hover:none)]:pointer-events-auto";
const INDENT = 12;
const FOLDER_PADDING = 8;
const FILE_PADDING = 20;

/** What the rows can do to the files they stand for. */
export interface ChangeActions {
  readonly stage: (entries: readonly ChangeEntry[]) => void;
  readonly unstage: (entries: readonly ChangeEntry[]) => void;
  readonly discard: (entries: readonly ChangeEntry[], many: boolean) => void;
  readonly openFile: (entry: ChangeEntry) => void;
  readonly copyPath: (entry: ChangeEntry, form: "absolute" | "relative") => void;
  /** Null where the server's file manager is not on this machine. */
  readonly reveal: { readonly label: string; readonly run: (entry: ChangeEntry) => void } | null;
}

export function SectionHeader({
  label,
  count,
  isCollapsed,
  onToggle,
  actions,
}: {
  label: string;
  count: number;
  isCollapsed: boolean;
  onToggle: () => void;
  actions?: ReactNode;
}) {
  return (
    <div className="pt-3 pr-3 pb-1 pl-1">
      <div className="group/section flex items-center gap-x-1 rounded-md pr-1 hover:bg-accent hover:text-accent-foreground">
        <Button
          variant="ghost"
          size="xs"
          className="h-auto min-h-6 min-w-0 flex-1 justify-start text-left"
          onClick={onToggle}
          aria-expanded={!isCollapsed}
        >
          <span className="min-w-0 flex-1 text-xs font-semibold tracking-wider text-foreground/70 uppercase group-hover/section:text-accent-foreground">
            <span className="flex min-w-0 items-center gap-1">
              <span className="min-w-0 truncate" title={label}>
                {label}
              </span>
              <span className="shrink-0 text-[11px] font-medium tabular-nums">{count}</span>
              <ChevronDown
                className={cn(
                  "size-3.5 shrink-0 transition-transform",
                  isCollapsed && "-rotate-90",
                )}
              />
            </span>
          </span>
        </Button>
        <div className="ml-auto flex shrink-0 items-center justify-end">{actions}</div>
      </div>
    </div>
  );
}

/** Stage, unstage and discard for a whole section. */
export function SectionActions({
  area,
  entries,
  disabled,
  actions,
}: {
  area: ChangeArea;
  entries: readonly ChangeEntry[];
  disabled: boolean;
  actions: ChangeActions;
}) {
  const gt = useGT();
  if (area === "conflicted") {
    return (
      <ActionButton
        icon={Check}
        title={gt`Mark all as resolved`}
        disabled={disabled}
        onClick={() => actions.stage(entries)}
      />
    );
  }
  return (
    <>
      <ActionButton
        icon={area === "untracked" ? Trash : Undo2}
        title={
          area === "untracked"
            ? gt`Delete all untracked files`
            : area === "staged"
              ? gt`Discard all staged changes`
              : gt`Discard all changes`
        }
        disabled={disabled}
        onClick={() => actions.discard(entries, true)}
      />
      {area === "staged" ? (
        <ActionButton
          icon={Minus}
          title={gt`Unstage all`}
          disabled={disabled}
          onClick={() => actions.unstage(entries)}
        />
      ) : (
        <ActionButton
          icon={Plus}
          title={gt`Stage all`}
          disabled={disabled}
          onClick={() => actions.stage(entries)}
        />
      )}
    </>
  );
}

export function FolderRow({
  name,
  area,
  depth,
  entries,
  isCollapsed,
  onToggle,
  hideActions,
  disabled,
  actions,
}: {
  name: string;
  area: ChangeArea;
  depth: number;
  entries: readonly ChangeEntry[];
  isCollapsed: boolean;
  onToggle: () => void;
  hideActions: boolean;
  disabled: boolean;
  actions: ChangeActions;
}) {
  const gt = useGT();
  const { resolvedTheme } = useTheme();
  return (
    <div
      className="group relative flex w-full items-center gap-1 py-1 pr-3 text-xs text-muted-foreground transition-colors hover:bg-accent/40 hover:text-foreground"
      style={{ paddingLeft: depth * INDENT + FOLDER_PADDING }}
    >
      <button
        type="button"
        className="flex min-w-0 flex-1 items-center gap-1 text-left"
        onClick={onToggle}
        aria-expanded={!isCollapsed}
      >
        <ChevronDown
          className={cn("size-3 shrink-0 transition-transform", isCollapsed && "-rotate-90")}
        />
        <PierreEntryIcon
          pathValue={name}
          kind="directory"
          theme={resolvedTheme}
          className="size-3 shrink-0"
        />
        <span className="min-w-0 flex-1 truncate">{name}</span>
      </button>
      <span className="w-4 shrink-0 text-center text-[10px] font-bold text-muted-foreground/80 tabular-nums">
        {entries.length}
      </span>
      {hideActions ? null : (
        <div className={ROW_ACTIONS_CLASS}>
          {area === "unstaged" || area === "untracked" ? (
            <>
              <ActionButton
                icon={area === "untracked" ? Trash : Undo2}
                title={area === "untracked" ? gt`Delete untracked in folder` : gt`Discard folder`}
                disabled={disabled}
                onClick={() => actions.discard(entries, true)}
              />
              <ActionButton
                icon={Plus}
                title={gt`Stage folder`}
                disabled={disabled}
                onClick={() => actions.stage(entries)}
              />
            </>
          ) : area === "staged" ? (
            <ActionButton
              icon={Minus}
              title={gt`Unstage folder`}
              disabled={disabled}
              onClick={() => actions.unstage(entries)}
            />
          ) : (
            <ActionButton
              icon={Check}
              title={gt`Mark as resolved`}
              disabled={disabled}
              onClick={() => actions.stage(entries)}
            />
          )}
        </div>
      )}
    </div>
  );
}

function ConflictBadge() {
  const gt = useGT();
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          role="img"
          aria-label={gt`Unresolved conflict`}
          className="inline-flex shrink-0 items-center text-destructive"
        >
          <TriangleAlert className="size-3.5" aria-hidden="true" />
        </span>
      </TooltipTrigger>
      <TooltipContent side="left" sideOffset={6}>
        {gt`Unresolved`}
      </TooltipContent>
    </Tooltip>
  );
}

export function EntryRow({
  entry,
  depth,
  showFolder,
  selected,
  open,
  onClick,
  onView,
  onRightClick,
  actions,
}: {
  entry: ChangeEntry;
  depth: number;
  showFolder: boolean;
  selected: boolean;
  /** Whether its comparison is on screen. */
  open: boolean;
  onClick: (event: MouseEvent) => void;
  onView: () => void;
  onRightClick: () => void;
  actions: ChangeActions;
}) {
  const gt = useGT();
  const { resolvedTheme } = useTheme();
  const folder = folderOf(entry.path);
  const hasFile = entry.status !== "deleted";
  const { reveal } = actions;
  return (
    <ContextMenu onOpenChange={(isOpen) => isOpen && onRightClick()}>
      <ContextMenuTrigger asChild>
        <div
          role="button"
          tabIndex={0}
          className={cn(
            "group relative flex cursor-pointer items-center gap-1 py-1 pr-3 transition-colors outline-none focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset",
            open ? "bg-accent hover:bg-accent" : "hover:bg-accent/40",
            !open && selected && "bg-accent/60",
          )}
          style={{ paddingLeft: depth * INDENT + FILE_PADDING }}
          onClick={onClick}
          onKeyDown={(event) => {
            if (event.target === event.currentTarget && event.key === "Enter") onView();
          }}
        >
          <PierreEntryIcon
            pathValue={entry.path}
            kind="file"
            theme={resolvedTheme}
            className="size-3.5 shrink-0"
          />
          <div className="min-w-0 flex-1 text-xs">
            <span
              className="block min-w-0 truncate"
              title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}
            >
              <span className="text-foreground">{fileName(entry.path)}</span>
              {showFolder && folder ? (
                <span className="ml-1.5 text-[11px] text-muted-foreground">{folder}</span>
              ) : null}
            </span>
          </div>
          {entry.area === "conflicted" ? (
            <ConflictBadge />
          ) : (
            <>
              <DiffLineCounts
                added={entry.added}
                removed={entry.removed}
                className="shrink-0 text-[10px] tabular-nums"
              />
              <span
                className="w-4 shrink-0 text-center text-[10px] font-bold"
                style={{ color: STATUS_COLORS[entry.status] }}
              >
                {STATUS_LETTERS[entry.status]}
              </span>
            </>
          )}
          <div className={ROW_ACTIONS_CLASS}>
            {hasFile ? (
              <ActionButton
                icon={FileText}
                title={gt`Open file`}
                onClick={() => actions.openFile(entry)}
              />
            ) : null}
            {entry.area === "conflicted" ? (
              <ActionButton
                icon={Check}
                title={gt`Mark as resolved`}
                onClick={() => actions.stage([entry])}
              />
            ) : null}
            {entry.area === "unstaged" || entry.area === "untracked" ? (
              <>
                <ActionButton
                  icon={entry.area === "untracked" ? Trash : Undo2}
                  title={
                    entry.area === "untracked"
                      ? gt`Delete untracked file`
                      : entry.status === "deleted"
                        ? gt`Restore file`
                        : gt`Discard changes`
                  }
                  onClick={() => actions.discard([entry], false)}
                />
                <ActionButton
                  icon={Plus}
                  title={gt({ context: "git, verb" })`Stage`}
                  onClick={() => actions.stage([entry])}
                />
              </>
            ) : null}
            {entry.area === "staged" ? (
              <ActionButton
                icon={Minus}
                title={gt({ context: "git, verb" })`Unstage`}
                onClick={() => actions.unstage([entry])}
              />
            ) : null}
          </div>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-52">
        <ContextMenuItem onSelect={onView}>
          <Eye className="size-3.5" />
          {gt`View changes`}
        </ContextMenuItem>
        <ContextMenuItem onSelect={() => actions.openFile(entry)} disabled={!hasFile}>
          <FileText className="size-3.5" />
          {gt`Open file`}
        </ContextMenuItem>
        {entry.area === "conflicted" ? (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onSelect={() => actions.stage([entry])}>
              <Check className="size-3.5" />
              {gt`Mark as resolved`}
            </ContextMenuItem>
          </>
        ) : null}
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={() => actions.copyPath(entry, "absolute")}>
          <Copy className="size-3.5" />
          {gt`Copy path`}
        </ContextMenuItem>
        <ContextMenuItem onSelect={() => actions.copyPath(entry, "relative")}>
          <Copy className="size-3.5" />
          {gt`Copy relative path`}
        </ContextMenuItem>
        {reveal ? (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onSelect={() => reveal.run(entry)} disabled={!hasFile}>
              <ExternalLink className="size-3.5" />
              {reveal.label}
            </ContextMenuItem>
          </>
        ) : null}
      </ContextMenuContent>
    </ContextMenu>
  );
}
