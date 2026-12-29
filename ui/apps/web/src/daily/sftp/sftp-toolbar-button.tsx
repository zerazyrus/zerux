import type { ReactNode } from "react";

import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";

/** Icon button with a tooltip. */
export function SftpToolbarButton({
  label,
  disabled,
  autoFocus,
  onClick,
  children,
}: {
  label: string;
  disabled?: boolean;
  autoFocus?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className={cn(
            "text-muted-foreground hover:text-foreground",
            disabled && "cursor-not-allowed opacity-50",
          )}
          aria-label={label}
          autoFocus={autoFocus}
          // A natively disabled button would not show its tooltip.
          aria-disabled={disabled}
          onClick={(event) => {
            if (disabled) event.preventDefault();
            else onClick();
          }}
        >
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={4}>
        {label}
      </TooltipContent>
    </Tooltip>
  );
}
