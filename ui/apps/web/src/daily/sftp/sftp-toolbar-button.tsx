import type { ReactNode } from "react";

import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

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
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant="ghost-muted"
            size="icon-xs"
            aria-label={label}
            autoFocus={autoFocus}
            // A natively disabled button would not show its tooltip.
            aria-disabled={disabled}
            onClick={(event) => {
              if (disabled) event.preventDefault();
              else onClick();
            }}
          />
        }
      >
        {children}
      </TooltipTrigger>
      <TooltipPopup side="bottom">{label}</TooltipPopup>
    </Tooltip>
  );
}
