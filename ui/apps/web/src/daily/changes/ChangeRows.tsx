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
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "../context-menu";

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

const ROW_CLASS =
  "group relative mx-1 flex h-7 items-center gap-2 rounded-md pr-1 text-xs outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset";
/** Out of the flow until the row is hovered or the keyboard reaches a button inside. */
const ROW_ACTIONS_CLASS =
  "pointer-events-none absolute right-1 flex shrink-0 items-center opacity-0 group-hover:pointer-events-auto group-hover:static group-hover:opacity-100 has-focus-visible:pointer-events-auto has-focus-visible:static has-focus-visible:opacity-100 [@media(hover:none)]:pointer-events-auto [@media(hover:none)]:static [@media(hover:none)]:opacity-100";
/** Gives way to the actions of a hovered row. */
const ROW_NOTE_CLASS =
  "flex shrink-0 items-center gap-2 pr-1 group-hover:hidden [@media(hover:none)]:flex";
const INDENT = 12;
const ROW_PADDING = 8;
/** Puts a file's icon below the icon of its folder, past the arrow. */
const TREE_FILE_PADDING = 28;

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
    <div className="mx-1 flex h-7 items-center rounded-md pr-1 hover:bg-accent">
      <button
        type="button"
        className="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md pl-2 text-left text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
        onClick={onToggle}
        aria-expanded={!isCollapsed}
      >
        <span className="min-w-0 truncate font-medium text-foreground" title={label}>
          {label}
        </span>
        <span className="shrink-0 text-muted-foreground tabular-nums">{count}</span>
        <ChevronDown
          className={cn(
            "size-3.5 shrink-0 text-muted-foreground transition-transform",
            isCollapsed && "-rotate-90",
          )}
        />
      </button>
      <div className="flex shrink-0 items-center">{actions}</div>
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
    <div className={ROW_CLASS}>
      <button
        type="button"
        className="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
        style={{ paddingLeft: depth * INDENT + ROW_PADDING }}
        onClick={onToggle}
        aria-expanded={!isCollapsed}
      >
        <ChevronDown
          className={cn(
            "size-3.5 shrink-0 text-muted-foreground transition-transform",
            isCollapsed && "-rotate-90",
          )}
        />
        <PierreEntryIcon
          pathValue={name}
          kind="directory"
          theme={resolvedTheme}
          className="size-3.5"
        />
        <span className="min-w-0 flex-1 truncate">{name}</span>
      </button>
      <span
        className={cn(
          ROW_NOTE_CLASS,
          "min-w-5 justify-center text-muted-foreground tabular-nums",
          hideActions && "group-hover:flex",
        )}
      >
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
      <TooltipTrigger
        render={
          <span
            role="img"
            aria-label={gt`Unresolved conflict`}
            className="inline-flex shrink-0 items-center text-destructive-foreground"
          />
        }
      >
        <TriangleAlert className="size-3.5" aria-hidden="true" />
      </TooltipTrigger>
      <TooltipPopup side="left">{gt`Unresolved`}</TooltipPopup>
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
      <ContextMenuTrigger
        render={
          <div
            role="button"
            tabIndex={0}
            className={cn(
              ROW_CLASS,
              "cursor-pointer",
              (open || selected) && "bg-foreground/[0.08] hover:bg-foreground/[0.08]",
            )}
            style={{ paddingLeft: showFolder ? ROW_PADDING : depth * INDENT + TREE_FILE_PADDING }}
            onClick={onClick}
            onKeyDown={(event) => {
              if (event.target === event.currentTarget && event.key === "Enter") onView();
            }}
          />
        }
      >
        <PierreEntryIcon
          pathValue={entry.path}
          kind="file"
          theme={resolvedTheme}
          className="size-3.5"
        />
        <span
          className="min-w-0 flex-1 truncate"
          title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}
        >
          {fileName(entry.path)}
          {showFolder && folder ? (
            <span className="ml-1.5 text-muted-foreground">{folder}</span>
          ) : null}
        </span>
        <span className={ROW_NOTE_CLASS}>
          {entry.area === "conflicted" ? (
            <ConflictBadge />
          ) : (
            <>
              <DiffLineCounts added={entry.added} removed={entry.removed} />
              <span
                className="w-4 text-center font-medium"
                style={{ color: STATUS_COLORS[entry.status] }}
              >
                {STATUS_LETTERS[entry.status]}
              </span>
            </>
          )}
        </span>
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
      </ContextMenuTrigger>
      <ContextMenuContent className="w-52">
        <ContextMenuItem onClick={onView}>
          <Eye />
          {gt`View changes`}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => actions.openFile(entry)} disabled={!hasFile}>
          <FileText />
          {gt`Open file`}
        </ContextMenuItem>
        {entry.area === "conflicted" ? (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onClick={() => actions.stage([entry])}>
              <Check />
              {gt`Mark as resolved`}
            </ContextMenuItem>
          </>
        ) : null}
        <ContextMenuSeparator />
        <ContextMenuItem onClick={() => actions.copyPath(entry, "absolute")}>
          <Copy />
          {gt`Copy path`}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => actions.copyPath(entry, "relative")}>
          <Copy />
          {gt`Copy relative path`}
        </ContextMenuItem>
        {reveal ? (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onClick={() => reveal.run(entry)} disabled={!hasFile}>
              <ExternalLink />
              {reveal.label}
            </ContextMenuItem>
          </>
        ) : null}
      </ContextMenuContent>
    </ContextMenu>
  );
}
