import type { LucideIcon } from "lucide-react";
import type { MouseEvent } from "react";

import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";

/** An icon in a row or in a section's header. */
export function ActionButton({
  icon: Icon,
  title,
  onClick,
  disabled = false,
  className,
}: {
  icon: LucideIcon;
  title: string;
  onClick: (event: MouseEvent) => void;
  disabled?: boolean;
  className?: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon-xs"
          className={cn(
            "text-muted-foreground hover:bg-background/70 hover:text-foreground",
            disabled && "cursor-not-allowed opacity-50",
            className,
          )}
          aria-label={title}
          aria-disabled={disabled}
          onClick={(event) => {
            event.stopPropagation();
            if (!disabled) onClick(event);
          }}
        >
          <Icon className="size-3.5" />
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={6}>
        {title}
      </TooltipContent>
    </Tooltip>
  );
}
