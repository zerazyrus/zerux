import { useGT } from "gt-react";
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from "../context-menu";
import type { GitHistoryItem } from "./git-history-types";
import { GIT_GRAPH_STASH_REF_PREFIX } from "./git-graph-types";
import type { GitGraphRequest } from "./git-graph-request";

/** `stash@{N}` for rows the server inserted from `git stash list`, else null. */
export function gitGraphStashSelector(item: GitHistoryItem): string | null {
  const ref = item.references?.find((candidate) =>
    candidate.id.startsWith(GIT_GRAPH_STASH_REF_PREFIX),
  );
  return ref ? ref.name : null;
}

export function GitGraphStashMenuContent({
  selector,
  onRequest,
}: {
  selector: string;
  onRequest: (request: GitGraphRequest) => void;
}) {
  const gt = useGT();
  return (
    <ContextMenuContent className="w-60">
      <ContextMenuItem
        onClick={() =>
          onRequest({
            kind: "run",
            action: { kind: "stash", operation: "apply", selector },
          })
        }
      >
        {gt`Apply stash`}
      </ContextMenuItem>
      <ContextMenuItem
        onClick={() =>
          onRequest({
            kind: "run",
            action: { kind: "stash", operation: "pop", selector },
          })
        }
      >
        {gt`Pop stash`}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem
        variant="destructive"
        onClick={() =>
          onRequest({
            kind: "confirm",
            title: gt`Drop stash`,
            description: gt`Permanently deletes ${{ selector }}.`,
            action: { kind: "stash", operation: "drop", selector },
            destructive: true,
          })
        }
      >
        {gt`Drop stash…`}
      </ContextMenuItem>
    </ContextMenuContent>
  );
}
