import { part, plural, useGT } from "gt-react";
import {
  ArrowDownUp,
  ArrowUp,
  Check,
  ChevronDown,
  CloudUpload,
  Loader2,
  Plus,
  RefreshCw,
  Sparkles,
  Square,
  type LucideIcon,
} from "lucide-react";

import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "../ui/menus";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";
import type { ChangesStatus } from "./change-entries";
import {
  actionBlock,
  countArea,
  primaryKind,
  type ActionKind,
  type CommitContext,
} from "./commit-actions";
import { ErrorCard } from "./ErrorCard";

const PRIMARY_ICONS: Partial<Record<ActionKind, LucideIcon>> = {
  commit: Check,
  stage: Plus,
  push: ArrowUp,
  sync: ArrowDownUp,
  publish: CloudUpload,
};
const COMMIT_KINDS = ["commit", "commit_push", "commit_sync", "amend", "commit_all"] as const;
const REMOTE_KINDS = ["sync", "pull", "push", "publish"] as const;
const MIN_ROWS = 2;
const MAX_ROWS = 12;
const ERROR_ID = "changes-command-error";

/** A command that failed, with everything it said. */
export interface CommandFailure {
  readonly title: string;
  readonly output: string;
}

function useActionLabel() {
  const gt = useGT();
  return (kind: ActionKind): string => {
    switch (kind) {
      case "commit":
        return gt({ context: "a git commit" })`Commit`;
      case "commit_push":
        return gt`Commit & Push`;
      case "commit_sync":
        return gt`Commit & Sync`;
      case "amend":
        return gt`Amend last commit`;
      case "commit_all":
        return gt`Commit all`;
      case "stage":
        return gt`Stage all`;
      case "fetch":
        return gt({ context: "git, verb" })`Fetch`;
      case "pull":
        return gt({ context: "git, verb" })`Pull`;
      case "push":
        return gt({ context: "git, verb" })`Push`;
      case "sync":
        return gt({ context: "git, verb" })`Sync`;
      case "publish":
        return gt`Publish branch`;
    }
  };
}

function useBlockText() {
  const gt = useGT();
  return (kind: ActionKind, context: CommitContext): string | null => {
    switch (actionBlock(kind, context)) {
      case null:
        return null;
      case "busy":
        return gt`Another command is running.`;
      case "conflicts":
        return gt`Resolve conflicts before committing`;
      case "no-message":
        return gt`Enter a commit message to commit`;
      case "nothing-staged":
        return gt`Stage at least one file to commit`;
      case "no-branch":
        return kind === "publish"
          ? gt`Check out a branch before publishing commits.`
          : gt`Check out a branch first.`;
      case "no-upstream":
        return gt`Publish the branch first.`;
      case "nothing-to-commit":
        return gt`Nothing to commit.`;
      case "published":
        return gt`The branch is already published.`;
    }
  };
}

function usePrimaryTitle() {
  const gt = useGT();
  const blockText = useBlockText();
  return (kind: ActionKind, context: CommitContext): string => {
    const { status } = context;
    const [ahead, behind] = [status.ahead ?? 0, status.behind ?? 0];
    if (context.running === null && kind === "commit" && status.entries.length === 0) {
      return status.upstream !== null
        ? gt`Nothing to commit. Branch is up to date.`
        : gt`Nothing to commit.`;
    }
    const blocked = blockText(kind, context);
    if (blocked !== null) return blocked;
    switch (kind) {
      case "stage":
        return gt`Stage all changes`;
      case "publish":
        return gt`Publish this branch to the remote`;
      case "sync":
        return gt`Pull ${{ behind }}, push ${{ ahead }}`;
      case "pull":
        return gt`${plural({ behind }, { one: part`Pull ${{ behind }} commit`, other: part`Pull ${{ behind }} commits` })}`;
      case "push":
        return gt`${plural({ ahead }, { one: part`Push ${{ ahead }} commit`, other: part`Push ${{ ahead }} commits` })}`;
      default:
        return gt`Commit staged changes`;
    }
  };
}

/** The short note at a menu entry's end: how far apart the branch and its remote are. */
function useMenuNote() {
  const gt = useGT();
  return (kind: ActionKind, status: ChangesStatus): string | null => {
    const [ahead, behind] = [status.ahead ?? 0, status.behind ?? 0];
    switch (kind) {
      case "commit_push":
      case "commit_sync":
        if (status.branch === null) return gt`No branch`;
        if (status.upstream === null) {
          return kind === "commit_push" ? gt`Sets upstream` : gt`Not published`;
        }
        if (kind === "commit_push") return ahead > 0 ? `↑${ahead}` : null;
        return (
          [behind > 0 ? `↓${behind}` : "", ahead > 0 ? `↑${ahead}` : ""]
            .filter(Boolean)
            .join(" ") || null
        );
      case "sync":
        return `↓${behind} ↑${ahead}`;
      case "pull":
        return `↓${behind}`;
      case "push":
        return `↑${ahead}`;
      default:
        return null;
    }
  };
}

function MessageBox({
  message,
  context,
  generating,
  describedBy,
  onChange,
  onGenerate,
  onStopGenerating,
  onSubmit,
}: {
  message: string;
  context: CommitContext;
  generating: boolean;
  describedBy: string | undefined;
  onChange: (message: string) => void;
  onGenerate: () => void;
  onStopGenerating: () => void;
  onSubmit: () => void;
}) {
  const gt = useGT();
  const { status, running, hasMessage } = context;
  const conflicts = countArea(status, "conflicted") > 0;
  const rows = Math.min(MAX_ROWS, Math.max(MIN_ROWS, message.split("\n").length));
  const generateBlock =
    running !== null
      ? gt`Another command is running.`
      : conflicts
        ? gt`Resolve conflicts before committing`
        : status.entries.length === 0
          ? gt`There are no changes to describe.`
          : hasMessage
            ? gt`Clear the message to regenerate.`
            : null;
  return (
    <div className="relative">
      <textarea
        rows={rows}
        value={message}
        disabled={running !== null || conflicts}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
          if (event.nativeEvent.isComposing) return;
          event.preventDefault();
          onSubmit();
        }}
        placeholder={gt({ context: "placeholder of the commit message box" })`Message`}
        aria-label={gt`Commit message`}
        aria-describedby={describedBy}
        className="mt-0.5 min-h-14 w-full resize-none appearance-none rounded-md border border-input bg-background px-2 py-1.5 pr-8 text-xs text-foreground shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-1 focus-visible:ring-ring disabled:cursor-not-allowed disabled:border-input disabled:bg-background disabled:text-foreground disabled:shadow-xs dark:bg-input/30 dark:disabled:bg-input/30"
      />
      {generating ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              onClick={onStopGenerating}
              aria-label={gt`Stop generating commit message`}
              className="group absolute top-1.5 right-1.5 inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive focus-visible:bg-destructive/10 focus-visible:text-destructive focus-visible:ring-1 focus-visible:ring-destructive/40 focus-visible:outline-none"
            >
              <RefreshCw className="size-3.5 animate-spin group-hover:hidden group-focus-visible:hidden" />
              <Square className="hidden size-3.5 fill-current group-hover:block group-focus-visible:block" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="left" sideOffset={6}>
            {gt`Generating commit message. Click to stop.`}
          </TooltipContent>
        </Tooltip>
      ) : (
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-disabled={generateBlock !== null}
              onClick={() => generateBlock === null && onGenerate()}
              aria-label={gt`Generate commit message with AI`}
              className={cn(
                "absolute top-1.5 right-1.5 inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-none",
                generateBlock !== null &&
                  "cursor-not-allowed opacity-40 hover:bg-transparent hover:text-muted-foreground",
              )}
            >
              <Sparkles className="size-3.5" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="left" sideOffset={6}>
            {generateBlock ?? gt`Generate commit message with AI`}
          </TooltipContent>
        </Tooltip>
      )}
    </div>
  );
}

function SplitButton({
  context,
  onRun,
}: {
  context: CommitContext;
  onRun: (kind: ActionKind) => void;
}) {
  const gt = useGT();
  const labelOf = useActionLabel();
  const titleOf = usePrimaryTitle();
  const blockText = useBlockText();
  const noteOf = useMenuNote();
  const { status, running } = context;
  const primary = primaryKind(context);
  const PrimaryIcon = PRIMARY_ICONS[primary];
  const title = titleOf(primary, context);
  const disabled = actionBlock(primary, context) !== null;
  // A command the wide button does not stand for spins on the arrow it was started from.
  const primarySpins = running !== null && running === primary;
  const menuSpins = running !== null && !primarySpins;
  const moreLabel = gt`More commit and remote actions`;
  const [ahead, behind] = [status.ahead ?? 0, status.behind ?? 0];
  const worthRunning = {
    sync: ahead > 0 && behind > 0,
    pull: behind > 0,
    push: ahead > 0,
    publish: true,
  };
  const remote = REMOTE_KINDS.filter(
    (kind) =>
      kind !== primary &&
      worthRunning[kind] &&
      actionBlock(kind, { ...context, running: null }) === null,
  );
  const item = (kind: ActionKind) => {
    const note = noteOf(kind, status);
    const blocked = blockText(kind, context);
    return (
      <DropdownMenuItem
        key={kind}
        className="min-h-7"
        disabled={blocked !== null}
        aria-description={blocked ?? undefined}
        onSelect={() => onRun(kind)}
      >
        <span className="min-w-0 truncate">{labelOf(kind)}</span>
        {note ? (
          <span className="ml-auto shrink-0 pl-3 text-2xs whitespace-nowrap text-muted-foreground tabular-nums">
            {note}
          </span>
        ) : null}
      </DropdownMenuItem>
    );
  };
  return (
    <div className="mt-1 flex min-w-0 items-stretch gap-1">
      <div className="flex min-w-0 flex-1 items-stretch">
        <Tooltip>
          <TooltipTrigger asChild>
            {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- a disabled button takes no focus, and its reason has to be reachable */}
            <span className="flex min-w-0 flex-1" tabIndex={disabled ? 0 : undefined}>
              <Button
                variant="outline"
                size="xs"
                disabled={disabled}
                onClick={() => onRun(primary)}
                className="w-full rounded-r-none px-3 text-[11px]"
              >
                {primarySpins ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : PrimaryIcon ? (
                  <PrimaryIcon className="size-3.5" aria-hidden="true" />
                ) : null}
                <span className="truncate">{labelOf(primary)}</span>
              </Button>
            </span>
          </TooltipTrigger>
          <TooltipContent side="top" sideOffset={6}>
            {title}
          </TooltipContent>
        </Tooltip>
        <DropdownMenu>
          <Tooltip>
            <TooltipTrigger asChild>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="outline"
                  size="xs"
                  className={cn(
                    "shrink-0 rounded-l-none border-l border-border px-1.5",
                    disabled && "opacity-50",
                  )}
                  aria-label={moreLabel}
                >
                  {menuSpins ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <ChevronDown className="size-3.5" />
                  )}
                </Button>
              </DropdownMenuTrigger>
            </TooltipTrigger>
            <TooltipContent side="top" sideOffset={6}>
              {moreLabel}
            </TooltipContent>
          </Tooltip>
          <DropdownMenuContent align="end" className="w-58 max-w-[calc(100vw-1rem)]">
            {COMMIT_KINDS.map(item)}
            <DropdownMenuSeparator />
            {remote.length > 0 ? (
              <>
                {remote.map(item)}
                <DropdownMenuSeparator />
              </>
            ) : null}
            {item("fetch")}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );
}

export function CommitArea({
  message,
  context,
  generating,
  failure,
  onMessageChange,
  onGenerate,
  onStopGenerating,
  onRun,
  onDismissFailure,
}: {
  message: string;
  context: CommitContext;
  generating: boolean;
  failure: CommandFailure | null;
  onMessageChange: (message: string) => void;
  onGenerate: () => void;
  onStopGenerating: () => void;
  onRun: (kind: ActionKind) => void;
  onDismissFailure: () => void;
}) {
  return (
    <div className="px-3 pb-2">
      <MessageBox
        message={message}
        context={context}
        generating={generating}
        describedBy={failure ? ERROR_ID : undefined}
        onChange={onMessageChange}
        onGenerate={onGenerate}
        onStopGenerating={onStopGenerating}
        onSubmit={() => actionBlock("commit", context) === null && onRun("commit")}
      />
      <SplitButton context={context} onRun={onRun} />
      {failure ? <ErrorCard id={ERROR_ID} {...failure} onDismiss={onDismissFailure} /> : null}
    </div>
  );
}
