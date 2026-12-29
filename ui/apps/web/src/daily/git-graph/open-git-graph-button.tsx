import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import { GitGraph } from "lucide-react";

import { useRightPanelStore } from "~/rightPanelStore";
import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

export function OpenGitGraphButton({ threadRef }: { threadRef: ScopedThreadRef }) {
  const gt = useGT();
  const label = gt`Open Git Graph`;
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost-muted"
            size="icon-xs"
            aria-label={label}
            data-testid="open-git-graph"
            onClick={() => useRightPanelStore.getState().open(threadRef, "graph")}
          />
        }
      >
        <GitGraph />
      </TooltipTrigger>
      <TooltipPopup side="bottom">{label}</TooltipPopup>
    </Tooltip>
  );
}
