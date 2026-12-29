import { useGT } from "gt-react";
import { Minus, Plus, X } from "lucide-react";

import { Button } from "~/components/ui/button";
import { Spinner } from "~/components/ui/spinner";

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
      className="flex min-h-10 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-t border-border/60 px-3 py-1.5"
      aria-busy={busy}
    >
      <span className="min-w-0 text-xs text-muted-foreground tabular-nums">
        {gt`${{ count: selectedCount }} selected`}
      </span>
      {busy ? (
        <span className="flex size-6 shrink-0 items-center justify-center">
          <Spinner size="sm" tone="muted" />
        </span>
      ) : (
        <Button
          variant="ghost-muted"
          size="icon-xs"
          onClick={onClear}
          aria-label={gt`Clear selection`}
        >
          <X />
        </Button>
      )}
      <div className="ml-auto flex flex-wrap gap-1.5">
        {stageableCount > 0 ? (
          <Button variant="outline" size="xs" onClick={onStage} disabled={busy}>
            <Plus />
            {gt`Stage (${{ count: stageableCount }})`}
          </Button>
        ) : null}
        {unstageableCount > 0 ? (
          <Button variant="outline" size="xs" onClick={onUnstage} disabled={busy}>
            <Minus />
            {gt`Unstage (${{ count: unstageableCount }})`}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
