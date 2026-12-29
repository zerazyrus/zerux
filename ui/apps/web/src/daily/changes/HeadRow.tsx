import { useGT } from "gt-react";
import { GitBranch, GitCommitHorizontal, TriangleAlert } from "lucide-react";
import type { ReactElement } from "react";

import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

import type { ChangesStatus } from "./change-entries";
import { DiffLineCounts } from "./DiffLineCounts";

const FOCUS_CLASS =
  "rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

function Hint({ text, children }: { text: string; children: ReactElement }) {
  return (
    <Tooltip>
      <TooltipTrigger render={children} />
      <TooltipPopup side="bottom" className="max-w-72 break-words">
        {text}
      </TooltipPopup>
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
          className={`flex min-w-0 items-center gap-1.5 font-medium text-warning-foreground ${FOCUS_CLASS}`}
          tabIndex={0}
        >
          <GitCommitHorizontal className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 truncate">{gt`Detached HEAD at ${{ commit }}`}</span>
        </span>
      </Hint>
    );
  }
  return (
    <Hint text={branch}>
      <span
        className={`flex min-w-0 items-center gap-1.5 font-medium text-foreground ${FOCUS_CLASS}`}
        tabIndex={0}
        aria-label={gt`Current branch: ${{ branch }}`}
      >
        <GitBranch className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="min-w-0 truncate">{branch}</span>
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
    <div role="status" className="flex min-w-0 flex-1 items-center gap-1.5">
      <TriangleAlert className="size-3.5 shrink-0 text-warning-foreground" aria-hidden="true" />
      <span className="shrink-0 font-medium text-warning-foreground">{verb}</span>
      <span className="min-w-0 flex-1 truncate text-muted-foreground">{branch}</span>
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
  return (
    <div className="flex min-h-10 shrink-0 items-center gap-2 border-b border-border/60 px-3 text-xs text-muted-foreground">
      {status.operation ? (
        <PausedOperation
          operation={status.operation}
          branch={status.branch}
          ready={!status.entries.some(({ area }) => area === "conflicted")}
          {...finish}
        />
      ) : (
        <>
          <HeadIdentity status={status} />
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
          <span className="ml-auto flex shrink-0">
            <DiffLineCounts added={added} removed={removed} />
          </span>
        </>
      )}
    </div>
  );
}
