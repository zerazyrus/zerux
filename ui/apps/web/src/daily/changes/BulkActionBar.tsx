import { useGT } from "gt-react";
import { Loader2, Minus, Plus, X } from "lucide-react";

import { Button } from "../ui/button";

const BUTTON_CLASS = "h-auto min-h-7 min-w-0 flex-auto wrap-anywhere whitespace-normal";

/** What can be done to the selected files, along the panel's bottom edge. */
export function BulkActionBar({
  selectedCount,
  stageableCount,
  unstageableCount,
  busy,
  onStage,
  onUnstage,
  onClear,
}: {
  selectedCount: number;
  stageableCount: number;
  unstageableCount: number;
  busy: boolean;
  onStage: () => void;
  onUnstage: () => void;
  onClear: () => void;
}) {
  const gt = useGT();
  return (
    <div
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-t border-border bg-background px-3 py-2"
      aria-busy={busy}
    >
      <div className="flex min-w-0 grow items-center justify-between gap-2">
        <span className="min-w-0 text-xs font-medium wrap-anywhere tabular-nums">
          {gt`${{ count: selectedCount }} selected`}
        </span>
        {busy ? (
          <span className="flex size-7 shrink-0 items-center justify-center">
            <Loader2 className="size-3.5 animate-spin text-muted-foreground" />
          </span>
        ) : (
          <Button
            variant="ghost"
            size="icon-sm"
            className="size-7 text-muted-foreground"
            onClick={onClear}
            aria-label={gt`Clear selection`}
          >
            <X className="size-3.5" />
          </Button>
        )}
      </div>
      <div className="flex min-w-0 grow flex-wrap gap-1.5">
        {stageableCount > 0 ? (
          <Button
            variant="secondary"
            size="xs"
            className={BUTTON_CLASS}
            onClick={onStage}
            disabled={busy}
          >
            <Plus className="size-3" />
            {gt`Stage (${{ count: stageableCount }})`}
          </Button>
        ) : null}
        {unstageableCount > 0 ? (
          <Button
            variant="secondary"
            size="xs"
            className={BUTTON_CLASS}
            onClick={onUnstage}
            disabled={busy}
          >
            <Minus className="size-3" />
            {gt`Unstage (${{ count: unstageableCount }})`}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
