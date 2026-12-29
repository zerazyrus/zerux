import type { LucideIcon } from "lucide-react";
import type { MouseEvent } from "react";

import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

/** An icon in a row or in a section's header. */
export function ActionButton({
  icon: Icon,
  title,
  onClick,
  disabled = false,
}: {
  icon: LucideIcon;
  title: string;
  onClick: (event: MouseEvent) => void;
  disabled?: boolean;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost-muted"
            size="icon-xs"
            aria-label={title}
            aria-disabled={disabled}
            onClick={(event) => {
              event.stopPropagation();
              if (!disabled) onClick(event);
            }}
          />
        }
      >
        <Icon />
      </TooltipTrigger>
      <TooltipPopup side="bottom">{title}</TooltipPopup>
    </Tooltip>
  );
}
