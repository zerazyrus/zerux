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
} from "../context-menu";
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
      <ContextMenuItem onClick={() => onRequest({ kind: "createBranch", startPoint: item.id })}>
        {gt`Create branch here…`}
      </ContextMenuItem>
      <ContextMenuItem
        onClick={() =>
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
        onClick={() =>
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
        onClick={() =>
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
              onClick={() =>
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
      <ContextMenuItem onClick={() => onCommitAction("copy-hash", item)}>
        {gt`Copy commit hash`}
      </ContextMenuItem>
      <ContextMenuItem onClick={() => onCommitAction("copy-message", item)}>
        {gt`Copy commit message`}
      </ContextMenuItem>
      <ContextMenuItem onClick={() => onCommitAction("open-remote", item)}>
        {gt`Open commit in browser`}
      </ContextMenuItem>
      <ContextMenuItem onClick={() => onCommitAction("explain", item)}>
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
      <span key="date" className="truncate tabular-nums text-muted-foreground">
        {item.timestamp ? formatDate(item.timestamp) : ""}
      </span>
    ),
    author: (
      <span key="author" className="truncate text-muted-foreground" title={item.authorEmail}>
        {item.author}
      </span>
    ),
    commit: (
      <span key="commit" className="truncate font-mono text-muted-foreground">
        {item.id.slice(0, 8)}
      </span>
    ),
  };
  return (
    <ContextMenu>
      <ContextMenuTrigger
        render={
          <div
            role="row"
            tabIndex={0}
            aria-expanded={expanded}
            data-testid="git-graph-commit"
            data-commit-id={item.id}
            className={cn(
              "grid cursor-pointer items-center gap-x-2 pr-2 text-xs outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
              expanded && "bg-accent",
              findMatch === "match" && "bg-warning/8",
              findMatch === "current" && "bg-warning/24 ring-1 ring-inset ring-warning/64",
            )}
            style={{
              gridTemplateColumns: "var(--git-graph-columns)",
              height: GIT_GRAPH_ROW_HEIGHT,
            }}
            onClick={onToggle}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                onToggle();
              }
            }}
          />
        }
      >
        <GitGraphRowSvg row={row} width={graphWidth} node={isHead ? "hollow" : "filled"} />
        <div className="flex min-w-0 items-center gap-1.5">
          <GitGraphRefBadges
            refs={item.references ?? []}
            color={row.color}
            currentBranch={currentBranch}
            onRequest={onRequest}
          />
          <span
            className={cn(
              "min-w-0 truncate",
              isHead && "font-medium",
              muted && "text-muted-foreground",
            )}
          >
            <GitGraphIssueText text={item.subject} linking={issueLinking} />
          </span>
        </div>
        {columns.map((column) => cells[column])}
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
