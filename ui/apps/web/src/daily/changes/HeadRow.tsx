import { useGT } from "gt-react";
import { GitCommitHorizontal, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";

import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";
import type { ChangesStatus } from "./change-entries";
import { DiffLineCounts } from "./DiffLineCounts";

const FOCUS_CLASS = "rounded-sm outline-none focus-visible:ring-1 focus-visible:ring-ring";

function Hint({ text, children }: { text: string; children: ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={6} className="max-w-72 break-words">
        {text}
      </TooltipContent>
    </Tooltip>
  );
}

function HeadIdentity({ status }: { status: ChangesStatus }) {
  const gt = useGT();
  const { branch, head } = status;
  if (branch === null) {
    const commit = head?.slice(0, 7) ?? "";
    return (
      <Hint text={gt`Detached HEAD at ${{ commit }}. New commits belong to no branch.`}>
        <span
          className={`flex max-w-full min-w-0 items-center gap-1 text-3xs leading-none font-medium text-[color:var(--git-decoration-modified)] ${FOCUS_CLASS}`}
          tabIndex={0}
        >
          <GitCommitHorizontal className="size-2.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 truncate">{gt`Detached HEAD at ${{ commit }}`}</span>
        </span>
      </Hint>
    );
  }
  return (
    <Hint text={branch}>
      <span
        className={`block max-w-full min-w-0 truncate font-mono text-[10.5px] font-medium text-foreground/90 ${FOCUS_CLASS}`}
        tabIndex={0}
        aria-label={gt`Current branch: ${{ branch }}`}
      >
        {branch}
      </span>
    </Hint>
  );
}

interface FinishProps {
  readonly busy: boolean;
  readonly onContinue: () => void;
  readonly onAbort: () => void;
}

/** A merge, rebase, cherry-pick or revert that git is waiting to finish; stands in for the branch. */
function PausedOperation({
  operation,
  branch,
  ready,
  busy,
  onContinue,
  onAbort,
}: {
  operation: NonNullable<ChangesStatus["operation"]>;
  branch: string | null;
  ready: boolean;
} & FinishProps) {
  const gt = useGT();
  const verb = {
    merge: gt`Merging`,
    rebase: gt`Rebasing`,
    "cherry-pick": gt`Cherry-picking`,
    revert: gt`Reverting`,
  }[operation];
  return (
    <div
      role="status"
      className="-mx-2 flex min-h-7 min-w-0 items-center gap-1.5 rounded-md bg-status-warning/12 px-2 py-1.5 dark:bg-status-warning/15"
    >
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="flex min-w-0 items-center gap-1.5">
          <TriangleAlert
            className="size-3.5 shrink-0 text-status-warning-text"
            aria-hidden="true"
          />
          <span className="truncate text-xs leading-4 font-medium text-status-warning-text">
            {verb}
          </span>
        </span>
        {branch ? (
          <span className="truncate text-2xs leading-3.5 text-muted-foreground">{branch}</span>
        ) : null}
      </span>
      <Button variant="ghost" size="xs" disabled={busy} onClick={onAbort}>
        {gt({ context: "git, stop a merge or rebase and undo it" })`Abort`}
      </Button>
      <Button variant="outline" size="xs" disabled={busy || !ready} onClick={onContinue}>
        {gt({ context: "git, go on with a merge or rebase" })`Continue`}
      </Button>
    </div>
  );
}

/** The branch, how far it is from its remote, and the lines changed in all. */
export function HeadRow({ status, ...finish }: { status: ChangesStatus } & FinishProps) {
  const gt = useGT();
  const [ahead, behind] = [status.ahead ?? 0, status.behind ?? 0];
  const upstream = status.upstream ?? "";
  let [added, removed] = [0, 0];
  for (const entry of status.entries) {
    added += entry.added ?? 0;
    removed += entry.removed ?? 0;
  }
  const hasStatusLine = ahead > 0 || behind > 0 || added > 0 || removed > 0;
  return (
    <div className="flex flex-col px-3 py-1">
      <div className="flex min-w-0 flex-col text-[11px] text-muted-foreground">
        {status.operation ? (
          <PausedOperation
            operation={status.operation}
            branch={status.branch}
            ready={!status.entries.some(({ area }) => area === "conflicted")}
            {...finish}
          />
        ) : (
          <>
            <div className="flex min-h-7 min-w-0 items-center gap-2">
              <span className="flex min-w-0 flex-1 items-center">
                <HeadIdentity status={status} />
              </span>
            </div>
            {hasStatusLine ? (
              <div className="flex h-5 min-w-0 items-center gap-1.5">
                {ahead > 0 ? (
                  <Hint text={gt`Commits not on ${{ upstream }} yet: ${{ ahead }}`}>
                    <span className={`shrink-0 tabular-nums ${FOCUS_CLASS}`} tabIndex={0}>
                      ↑{ahead}
                    </span>
                  </Hint>
                ) : null}
                {behind > 0 ? (
                  <Hint text={gt`Commits to pull from ${{ upstream }}: ${{ behind }}`}>
                    <span className={`shrink-0 tabular-nums ${FOCUS_CLASS}`} tabIndex={0}>
                      ↓{behind}
                    </span>
                  </Hint>
                ) : null}
                <span className="min-w-0 flex-1" aria-hidden="true" />
                <DiffLineCounts
                  added={added}
                  removed={removed}
                  className="inline-flex shrink-0 items-center tabular-nums"
                />
              </div>
            ) : null}
          </>
        )}
      </div>
    </div>
  );
}
