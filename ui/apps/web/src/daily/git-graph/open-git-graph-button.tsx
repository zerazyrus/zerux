import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import { GitGraph } from "lucide-react";

import { useRightPanelStore } from "~/rightPanelStore";
import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";

export function OpenGitGraphButton({
  threadRef,
  className,
}: {
  threadRef: ScopedThreadRef;
  className?: string;
}) {
  const gt = useGT();
  const label = gt`Open Git Graph`;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon-xs"
          className={className}
          aria-label={label}
          data-testid="open-git-graph"
          onClick={() => useRightPanelStore.getState().open(threadRef, "graph")}
        >
          <GitGraph className="size-3.5" />
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={6}>
        {label}
      </TooltipContent>
    </Tooltip>
  );
}
