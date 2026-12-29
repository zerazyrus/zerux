import { useGT } from "gt-react";
import { Archive, Cloud, GitBranch, Tag } from "lucide-react";
import type { CSSProperties } from "react";

import { Badge } from "~/components/ui/badge";
import { cn } from "~/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "../context-menu";
import { splitRemoteBranchName, type GitHistoryItemRef } from "./git-history-types";
import type { GitGraphRequest } from "./git-graph-request";
import { GitGraphStashMenuContent } from "./git-graph-stash-menu";
import { GIT_GRAPH_STASH_REF_PREFIX } from "./git-graph-types";

type BadgeGroup = {
  ref: GitHistoryItemRef;
  /** Remotes whose same-named branch sits on this commit, shown inside the local badge. */
  remotes: string[];
};

function groupRefs(refs: readonly GitHistoryItemRef[]): BadgeGroup[] {
  const localNames = new Set(
    refs.filter((ref) => ref.category === "branches").map((ref) => ref.name),
  );
  const groups = new Map<string, BadgeGroup>();
  const standalone: BadgeGroup[] = [];
  for (const ref of refs) {
    if (ref.category === "branches") {
      groups.set(ref.name, groups.get(ref.name) ?? { ref, remotes: [] });
      continue;
    }
    const split = ref.category === "remote branches" ? splitRemoteBranchName(ref.name) : null;
    if (split && localNames.has(split.branchName)) {
      const group = groups.get(split.branchName);
      if (group) {
        group.remotes.push(split.remoteName);
      } else {
        groups.set(split.branchName, {
          ref:
            refs.find(
              (candidate) =>
                candidate.category === "branches" && candidate.name === split.branchName,
            ) ?? ref,
          remotes: [split.remoteName],
        });
      }
      continue;
    }
    standalone.push({ ref, remotes: [] });
  }
  return [...groups.values(), ...standalone];
}

function BadgeMenu({
  group,
  currentBranch,
  onRequest,
}: {
  group: BadgeGroup;
  currentBranch: string | null;
  onRequest: (request: GitGraphRequest) => void;
}) {
  const gt = useGT();
  const { ref } = group;
  const isCurrent = ref.category === "branches" && ref.name === currentBranch;
  if (ref.id.startsWith(GIT_GRAPH_STASH_REF_PREFIX)) {
    return <GitGraphStashMenuContent selector={ref.name} onRequest={onRequest} />;
  }
  if (ref.category === "remote branches") {
    const split = splitRemoteBranchName(ref.name);
    return (
      <ContextMenuContent className="w-60">
        {split ? (
          <ContextMenuItem
            onClick={() =>
              onRequest({
                kind: "run",
                action: {
                  kind: "checkoutRemoteBranch",
                  remoteBranch: ref.name,
                  localName: split.branchName,
                },
              })
            }
          >
            {gt`Checkout as local branch`}
          </ContextMenuItem>
        ) : null}
        <ContextMenuItem
          onClick={() =>
            onRequest({
              kind: "confirm",
              title: gt`Merge branch`,
              description: `${ref.name} → ${currentBranch ?? "HEAD"}`,
              action: { kind: "merge", ref: ref.name },
            })
          }
        >
          {gt`Merge into current branch…`}
        </ContextMenuItem>
      </ContextMenuContent>
    );
  }
  if (ref.category === "tags") {
    return (
      <ContextMenuContent className="w-60">
        <ContextMenuItem
          onClick={() =>
            onRequest({
              kind: "run",
              action: { kind: "checkout", ref: ref.name },
            })
          }
        >
          {gt`Checkout tag (detached)`}
        </ContextMenuItem>
      </ContextMenuContent>
    );
  }
  return (
    <ContextMenuContent className="w-60">
      <ContextMenuItem
        disabled={isCurrent}
        onClick={() =>
          onRequest({
            kind: "run",
            action: { kind: "checkout", ref: ref.name },
          })
        }
      >
        {gt`Checkout branch`}
      </ContextMenuItem>
      <ContextMenuItem
        disabled={isCurrent}
        onClick={() =>
          onRequest({
            kind: "confirm",
            title: gt`Merge branch`,
            description: `${ref.name} → ${currentBranch ?? "HEAD"}`,
            action: { kind: "merge", ref: ref.name },
          })
        }
      >
        {gt`Merge into current branch…`}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem
        disabled={isCurrent}
        variant="destructive"
        onClick={() =>
          onRequest({
            kind: "confirm",
            title: gt`Delete branch`,
            description: gt`Deletes the local branch. Unmerged commits are refused unless forced.`,
            action: { kind: "deleteBranch", name: ref.name, force: false },
            destructive: true,
          })
        }
      >
        {gt`Delete branch…`}
      </ContextMenuItem>
    </ContextMenuContent>
  );
}

export function GitGraphRefBadges({
  refs,
  color,
  currentBranch,
  onRequest,
}: {
  refs: readonly GitHistoryItemRef[];
  /** The commit's lane color; every badge on the row shares it. */
  color: string;
  currentBranch: string | null;
  onRequest: (request: GitGraphRequest) => void;
}) {
  const gt = useGT();
  if (refs.length === 0) {
    return null;
  }
  return (
    // Menu items render in a portal but still bubble through React to the row's toggle.
    <span
      className="flex max-w-3/5 shrink-0 items-center gap-1 overflow-hidden"
      onClick={(event) => event.stopPropagation()}
    >
      {groupRefs(refs).map((group) => {
        const { ref } = group;
        const Icon = ref.id.startsWith(GIT_GRAPH_STASH_REF_PREFIX)
          ? Archive
          : ref.category === "tags"
            ? Tag
            : ref.category === "remote branches"
              ? Cloud
              : GitBranch;
        const isCurrent = ref.category === "branches" && ref.name === currentBranch;
        const remoteSplit =
          ref.category === "remote branches" ? splitRemoteBranchName(ref.name) : null;
        // Double-click checks the branch out.
        const checkoutOnDoubleClick =
          ref.category === "branches" && !isCurrent
            ? (): void =>
                onRequest({
                  kind: "run",
                  action: { kind: "checkout", ref: ref.name },
                })
            : remoteSplit
              ? (): void =>
                  onRequest({
                    kind: "run",
                    action: {
                      kind: "checkoutRemoteBranch",
                      remoteBranch: ref.name,
                      localName: remoteSplit.branchName,
                    },
                  })
              : undefined;
        return (
          <ContextMenu key={ref.id}>
            <ContextMenuTrigger
              render={
                <Badge
                  variant="label"
                  data-testid="git-graph-ref"
                  className={cn(
                    "max-w-72 shrink justify-start",
                    isCurrent && "border-(--label)",
                    checkoutOnDoubleClick && "cursor-pointer",
                  )}
                  title={checkoutOnDoubleClick ? gt`Double-click to checkout` : undefined}
                  onDoubleClick={checkoutOnDoubleClick}
                  style={{ "--label": color } as CSSProperties}
                />
              }
            >
              <Icon />
              <span className="min-w-0 truncate">{ref.name}</span>
              {group.remotes.map((remote) => (
                <span key={remote} className="min-w-0 truncate font-normal opacity-70">
                  {remote}
                </span>
              ))}
            </ContextMenuTrigger>
            <BadgeMenu group={group} currentBranch={currentBranch} onRequest={onRequest} />
          </ContextMenu>
        );
      })}
    </span>
  );
}
