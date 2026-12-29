import type { ReactNode } from "react";
import { useGT, useLocale } from "gt-react";
import { cn } from "~/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "../ui/menus";
import type { GitGraphColumn } from "./git-graph-columns";
import type { GitHistoryItem } from "./git-history-types";
import { GitGraphRefBadges } from "./git-graph-ref-badges";
import type { GitGraphRequest } from "./git-graph-request";
import type { GitGraphRow } from "./git-graph-layout";
import { GIT_GRAPH_ROW_HEIGHT, GitGraphRowSvg } from "./git-graph-lanes-svg";
import { GitGraphIssueText } from "./git-graph-issue-text";
import { GitGraphStashMenuContent, gitGraphStashSelector } from "./git-graph-stash-menu";
import type { GitGraphIssueLinking } from "./git-graph-types";

const pad = (value: number): string => String(value).padStart(2, "0");

export type GitGraphCommitAction = "open-remote" | "copy-hash" | "copy-message" | "explain";

/** Writes a time as `29 Oct 2026 17:00`, with the month in the app's language. */
export function useGitGraphDateFormat(): (timestamp: number) => string {
  const months = new Intl.DateTimeFormat(useLocale(), { month: "short" });
  return (timestamp) => {
    const date = new Date(timestamp);
    const month = months.format(date);
    return `${date.getDate()} ${month} ${date.getFullYear()} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
  };
}

function CommitMenu({
  item,
  currentBranch,
  onRequest,
  onCommitAction,
}: {
  item: GitHistoryItem;
  currentBranch: string | null;
  onRequest: (request: GitGraphRequest) => void;
  onCommitAction: (action: GitGraphCommitAction, item: GitHistoryItem) => void;
}) {
  const gt = useGT();
  const shortId = item.id.slice(0, 7);
  const target = currentBranch ?? "HEAD";
  const mainline = item.parentIds.length > 1 ? { mainline: 1 } : {};
  return (
    <ContextMenuContent className="w-64">
      <ContextMenuItem onSelect={() => onRequest({ kind: "createBranch", startPoint: item.id })}>
        {gt`Create branch here…`}
      </ContextMenuItem>
      <ContextMenuItem
        onSelect={() =>
          onRequest({
            kind: "confirm",
            title: gt`Checkout commit`,
            description: gt`Checks out ${{ commit: shortId }} as a detached HEAD.`,
            action: { kind: "checkout", ref: item.id },
          })
        }
      >
        {gt`Checkout (detached)…`}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem
        onSelect={() =>
          onRequest({
            kind: "confirm",
            title: gt`Cherry-pick commit`,
            description: `${shortId} → ${target}`,
            action: { kind: "cherryPick", commit: item.id, ...mainline },
          })
        }
      >
        {gt`Cherry-pick…`}
      </ContextMenuItem>
      <ContextMenuItem
        onSelect={() =>
          onRequest({
            kind: "confirm",
            title: gt`Revert commit`,
            description: gt`Creates a commit on ${{ target }} that undoes ${{ commit: shortId }}.`,
            action: { kind: "revert", commit: item.id, ...mainline },
          })
        }
      >
        {gt`Revert…`}
      </ContextMenuItem>
      <ContextMenuSub>
        <ContextMenuSubTrigger>{gt`Reset ${{ target }} to this commit`}</ContextMenuSubTrigger>
        <ContextMenuSubContent className="w-56">
          {(["soft", "mixed", "hard"] as const).map((mode) => (
            <ContextMenuItem
              key={mode}
              variant={mode === "hard" ? "destructive" : "default"}
              onSelect={() =>
                onRequest({
                  kind: "confirm",
                  title: gt`Reset (${{ mode }})`,
                  description:
                    mode === "hard"
                      ? gt`Moves ${{ target }} to ${{ commit: shortId }} and discards every uncommitted change.`
                      : gt`Moves ${{ target }} to ${{ commit: shortId }} and keeps changes in the working tree.`,
                  action: { kind: "reset", commit: item.id, mode },
                  destructive: mode === "hard",
                })
              }
            >
              {mode === "soft"
                ? gt`Soft — keep changes staged`
                : mode === "mixed"
                  ? gt`Mixed — keep changes unstaged`
                  : gt`Hard — discard changes…`}
            </ContextMenuItem>
          ))}
        </ContextMenuSubContent>
      </ContextMenuSub>
      <ContextMenuSeparator />
      <ContextMenuItem onSelect={() => onCommitAction("copy-hash", item)}>
        {gt`Copy commit hash`}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => onCommitAction("copy-message", item)}>
        {gt`Copy commit message`}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => onCommitAction("open-remote", item)}>
        {gt`Open commit in browser`}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => onCommitAction("explain", item)}>
        {gt`Explain changes`}
      </ContextMenuItem>
    </ContextMenuContent>
  );
}

export function GitGraphCommitRow({
  item,
  row,
  graphWidth,
  columns,
  isHead,
  expanded,
  currentBranch,
  onToggle,
  onRequest,
  onCommitAction,
  issueLinking,
  findMatch,
}: {
  item: GitHistoryItem;
  row: GitGraphRow;
  graphWidth: number;
  columns: readonly GitGraphColumn[];
  isHead: boolean;
  expanded: boolean;
  currentBranch: string | null;
  onToggle: () => void;
  onRequest: (request: GitGraphRequest) => void;
  onCommitAction: (action: GitGraphCommitAction, item: GitHistoryItem) => void;
  issueLinking: GitGraphIssueLinking | null;
  findMatch: "match" | "current" | undefined;
}) {
  // Merge commits are muted so the work they bring in stands out.
  const muted = item.parentIds.length > 1;
  const stashSelector = gitGraphStashSelector(item);
  const formatDate = useGitGraphDateFormat();
  const cells: Record<GitGraphColumn, ReactNode> = {
    date: (
      <span
        key="date"
        className={cn("truncate tabular-nums text-muted-foreground", muted && "opacity-50")}
      >
        {item.timestamp ? formatDate(item.timestamp) : ""}
      </span>
    ),
    author: (
      <span
        key="author"
        className={cn("truncate text-muted-foreground", muted && "opacity-50")}
        title={item.authorEmail}
      >
        {item.author}
      </span>
    ),
    commit: (
      <span
        key="commit"
        className={cn(
          "truncate font-mono text-[12px] text-muted-foreground",
          muted && "opacity-50",
        )}
      >
        {item.id.slice(0, 8)}
      </span>
    ),
  };
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          role="row"
          tabIndex={0}
          aria-expanded={expanded}
          data-testid="git-graph-commit"
          data-commit-id={item.id}
          className={cn(
            "grid cursor-pointer items-center gap-x-2 pr-2 hover:bg-accent/60 focus-visible:outline-none",
            expanded && "bg-accent",
            findMatch === "match" && "bg-amber-500/10",
            findMatch === "current" && "bg-amber-500/25 ring-1 ring-inset ring-amber-500/70",
          )}
          style={{ gridTemplateColumns: "var(--git-graph-columns)", height: GIT_GRAPH_ROW_HEIGHT }}
          onClick={onToggle}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              onToggle();
            }
          }}
        >
          <GitGraphRowSvg row={row} width={graphWidth} node={isHead ? "hollow" : "filled"} />
          <div className="flex min-w-0 items-center gap-1">
            <GitGraphRefBadges
              refs={item.references ?? []}
              color={row.color}
              currentBranch={currentBranch}
              onRequest={onRequest}
            />
            <span className={cn("truncate", isHead && "font-semibold", muted && "opacity-50")}>
              <GitGraphIssueText text={item.subject} linking={issueLinking} />
            </span>
          </div>
          {columns.map((column) => cells[column])}
        </div>
      </ContextMenuTrigger>
      {stashSelector ? (
        <GitGraphStashMenuContent selector={stashSelector} onRequest={onRequest} />
      ) : (
        <CommitMenu
          item={item}
          currentBranch={currentBranch}
          onRequest={onRequest}
          onCommitAction={onCommitAction}
        />
      )}
    </ContextMenu>
  );
}
