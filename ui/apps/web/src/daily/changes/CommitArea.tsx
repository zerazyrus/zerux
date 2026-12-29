import { part, plural, useGT } from "gt-react";
import {
  ArrowDownUp,
  ArrowUp,
  Check,
  ChevronDown,
  CloudUpload,
  Plus,
  Sparkles,
  Square,
  type LucideIcon,
} from "lucide-react";

import { Button } from "~/components/ui/button";
import { Group, GroupSeparator } from "~/components/ui/group";
import { Menu, MenuPopup, MenuItem, MenuSeparator, MenuTrigger } from "~/components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { Spinner } from "~/components/ui/spinner";
import { Textarea } from "~/components/ui/textarea";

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
      <Textarea
        size="sm"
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
        className="[&_textarea]:resize-none [&_textarea]:pr-8"
      />
      {generating ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                variant="ghost-destructive"
                size="icon-xs"
                onClick={onStopGenerating}
                aria-label={gt`Stop generating commit message`}
                className="group absolute top-1 right-1"
              />
            }
          >
            <Spinner className="group-hover:hidden group-focus-visible:hidden" />
            <Square className="hidden fill-current group-hover:block group-focus-visible:block" />
          </TooltipTrigger>
          <TooltipPopup side="left">{gt`Generating commit message. Click to stop.`}</TooltipPopup>
        </Tooltip>
      ) : (
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                variant="ghost-muted"
                size="icon-xs"
                aria-disabled={generateBlock !== null}
                onClick={() => generateBlock === null && onGenerate()}
                aria-label={gt`Generate commit message with AI`}
                className="absolute top-1 right-1"
              />
            }
          >
            <Sparkles />
          </TooltipTrigger>
          <TooltipPopup side="left">
            {generateBlock ?? gt`Generate commit message with AI`}
          </TooltipPopup>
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
      <MenuItem
        key={kind}
        disabled={blocked !== null}
        aria-description={blocked ?? undefined}
        onClick={() => onRun(kind)}
      >
        <span className="min-w-0 truncate">{labelOf(kind)}</span>
        {note ? (
          <span className="ml-auto shrink-0 pl-3 text-xs text-muted-foreground tabular-nums">
            {note}
          </span>
        ) : null}
      </MenuItem>
    );
  };
  return (
    <Group className="w-full">
      <Tooltip>
        <TooltipTrigger
          render={
            // Not `disabled`, which would keep the reason in the tooltip from showing.
            <Button
              variant="outline"
              size="sm"
              className="min-w-0 flex-1"
              aria-disabled={disabled}
              onClick={() => !disabled && onRun(primary)}
            />
          }
        >
          {primarySpins ? <Spinner /> : PrimaryIcon ? <PrimaryIcon aria-hidden="true" /> : null}
          <span className="truncate">{labelOf(primary)}</span>
        </TooltipTrigger>
        <TooltipPopup side="top">{title}</TooltipPopup>
      </Tooltip>
      <GroupSeparator />
      <Menu>
        <Tooltip>
          <TooltipTrigger
            render={
              <MenuTrigger
                render={<Button variant="outline" size="icon-sm" aria-label={moreLabel} />}
              />
            }
          >
            {menuSpins ? <Spinner /> : <ChevronDown />}
          </TooltipTrigger>
          <TooltipPopup side="top">{moreLabel}</TooltipPopup>
        </Tooltip>
        <MenuPopup align="end" className="w-60">
          {COMMIT_KINDS.map(item)}
          <MenuSeparator />
          {remote.length > 0 ? (
            <>
              {remote.map(item)}
              <MenuSeparator />
            </>
          ) : null}
          {item("fetch")}
        </MenuPopup>
      </Menu>
    </Group>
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
    <div className="flex shrink-0 flex-col gap-2 px-3 pt-3 pb-1">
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
