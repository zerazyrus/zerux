import { part, plural, useGT } from "gt-react";
import { Trash, Undo2 } from "lucide-react";

import { Button } from "../ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/overlays";
import { discardDeletes, fileName, type ChangeEntry } from "./change-entries";

/** Changes waiting for the user to confirm that they may be lost; all of one section. */
export interface PendingDiscard {
  readonly entries: readonly ChangeEntry[];
  /** Whether a whole section or folder was picked, rather than one file. */
  readonly many: boolean;
}

function useDiscardCopy() {
  const gt = useGT();
  return ({ entries, many }: PendingDiscard) => {
    const entry = entries[0];
    const count = entries.length;
    const deletes = entry !== undefined && discardDeletes(entry);
    const remove = gt({ context: "button, deletes files" })`Delete`;
    if (!many && entry) {
      const name = fileName(entry.path);
      if (deletes) {
        return {
          title: remove,
          description: gt`This will permanently delete this file. This cannot be undone.`,
          confirm: remove,
          deletes,
        };
      }
      if (entry.status === "deleted") {
        return {
          title: gt`Restore "${{ name }}"?`,
          description: gt`This will restore the last staged version and discard the deletion. This cannot be undone.`,
          confirm: gt({ context: "button, brings a deleted file back" })`Restore`,
          deletes,
        };
      }
      return {
        title: gt`Discard changes to "${{ name }}"?`,
        description: gt`This will revert the unstaged changes to this file. This cannot be undone.`,
        confirm: gt({ context: "button, throws changes away" })`Discard`,
        deletes,
      };
    }
    if (deletes) {
      return {
        title: remove,
        description: gt`${plural(
          { count },
          {
            one: part`This will permanently delete ${{ count }} untracked file. This cannot be undone.`,
            other: part`This will permanently delete these ${{ count }} untracked files. This cannot be undone.`,
          },
        )}`,
        confirm: remove,
        deletes,
      };
    }
    if (entry?.area === "staged") {
      return {
        title: gt`Discard all staged changes?`,
        description: gt`This will revert staged changes and delete staged new files. Files that also have unstaged changes are only unstaged and keep those changes. This cannot be undone.`,
        confirm: gt`Discard all`,
        deletes,
      };
    }
    return {
      title: gt`Discard all unstaged changes?`,
      description: gt`${plural(
        { count },
        {
          one: part`This will revert the unstaged changes to ${{ count }} file. This cannot be undone.`,
          other: part`This will revert the unstaged changes to these ${{ count }} files. This cannot be undone.`,
        },
      )}`,
      confirm: gt`Discard all`,
      deletes,
    };
  };
}

export function DiscardDialog({
  pending,
  onCancel,
  onConfirm,
}: {
  pending: PendingDiscard | null;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const gt = useGT();
  const copyOf = useDiscardCopy();
  const copy = pending && copyOf(pending);
  const count = pending?.entries.length ?? 0;
  const Icon = copy?.deletes ? Trash : Undo2;
  return (
    <Dialog open={pending !== null} onOpenChange={(open) => !open && onCancel()}>
      <DialogContent className="max-w-md sm:max-w-md">
        <DialogHeader>
          <DialogTitle className="text-sm">{copy?.title}</DialogTitle>
          <DialogDescription className="text-xs">{copy?.description}</DialogDescription>
        </DialogHeader>
        {pending?.many ? (
          <div className="rounded-md border border-border/70 bg-muted/35 px-3 py-2 text-xs text-muted-foreground">
            {gt`${plural(
              { count },
              { one: part`${{ count }} file`, other: part`${{ count }} files` },
            )}`}
          </div>
        ) : (
          <div className="rounded-md border border-border/70 bg-muted/35 px-3 py-2 text-xs">
            <div className="font-medium break-all text-foreground">{pending?.entries[0]?.path}</div>
          </div>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onCancel}>
            {gt`Cancel`}
          </Button>
          {/* oxlint-disable-next-line jsx-a11y/no-autofocus -- Enter confirms what was just asked for */}
          <Button variant="destructive" autoFocus onClick={onConfirm}>
            <Icon className="size-4" />
            {copy?.confirm}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
