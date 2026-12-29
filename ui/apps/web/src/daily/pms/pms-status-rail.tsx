import { History } from "lucide-react";
import { pmsText } from "./pms-text";
import { cn } from "~/lib/utils";
import {
  PMS_TICKET_STATUS_PHASES,
  type PmsStatusOption,
  type PmsStatusStep,
  type PmsTicketPhase,
} from "./pms-types";

function phaseLabel(phase: PmsTicketPhase): string {
  switch (phase) {
    case "reception":
      return pmsText("Intake");
    case "processing":
      return pmsText("Processing");
    case "testing":
      return pmsText("Testing");
    case "closing":
      return pmsText("Closing");
  }
}

/**
 * The status column of the PMS status modal: every status by phase, the current one marked, and
 * only the moves the server workflow allows from it selectable.
 */
export function PmsStatusRail({
  current,
  selected,
  allowed,
  options,
  steps,
  disabled,
  onSelect,
}: {
  current: string;
  selected: string;
  allowed: PmsStatusOption[];
  options: PmsStatusOption[];
  steps: Record<string, PmsStatusStep>;
  disabled: boolean;
  onSelect: (status: string) => void;
}) {
  const allowedValues = new Set(allowed.map((option) => option.value));
  const known = [...options, ...allowed];
  return (
    <nav
      className="hidden w-56 shrink-0 flex-col gap-4 overflow-y-auto border-r px-2 py-4 @2xl:flex"
      aria-label={pmsText("Change status")}
    >
      {(Object.keys(PMS_TICKET_STATUS_PHASES) as PmsTicketPhase[]).map((phase) => (
        <div key={phase} className="flex flex-col gap-0.5">
          <span className="px-2 pb-1 text-xs text-muted-foreground">{phaseLabel(phase)}</span>
          {PMS_TICKET_STATUS_PHASES[phase].map((status: string) => {
            const isCurrent = status === current;
            const isSelected = status === selected;
            const selectable = isCurrent || allowedValues.has(status);
            const step = steps[status];
            return (
              <button
                key={status}
                type="button"
                disabled={disabled || !selectable}
                onClick={() => onSelect(status)}
                className={cn(
                  "flex cursor-pointer flex-col items-start gap-0.5 rounded-md px-2 py-1.5 text-left text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                  isSelected ? "bg-accent text-accent-foreground" : "hover:bg-accent/50",
                  !selectable && "cursor-not-allowed text-muted-foreground/60 hover:bg-transparent",
                )}
              >
                <span className="flex w-full items-center gap-2">
                  <span className={cn("min-w-0 flex-1 truncate", isSelected && "font-medium")}>
                    {known.find((option) => option.value === status)?.label ?? status}
                  </span>
                  {isCurrent ? (
                    <History
                      className="size-3.5 shrink-0 text-muted-foreground"
                      aria-label={pmsText("Current status")}
                    />
                  ) : null}
                </span>
                {step && step.state !== "not_yet" && step.by ? (
                  <span className="flex w-full min-w-0 flex-col text-2xs leading-tight text-muted-foreground">
                    <span className="truncate">{step.by}</span>
                    <span className="tabular-nums">{step.at.slice(0, 16)}</span>
                  </span>
                ) : null}
              </button>
            );
          })}
        </div>
      ))}
    </nav>
  );
}
