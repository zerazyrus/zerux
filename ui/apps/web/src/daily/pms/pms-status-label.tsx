import type { CSSProperties } from "react";

import { Badge } from "~/components/ui/badge";
import { cn } from "~/lib/utils";
import type { PmsStatusOption } from "./pms-types";

/** Status with the dot color PMS assigns, so it reads the same as the PMS web and CloudWORK app. */
export function PmsStatusLabel({
  status,
  options,
  className,
}: {
  status: string;
  options: PmsStatusOption[] | undefined;
  className?: string;
}) {
  const option = options?.find((entry) => entry.value === status);
  return (
    <span className={cn("inline-flex min-w-0 items-center gap-1.5", className)}>
      <span
        className="size-2 shrink-0 rounded-full bg-muted-foreground"
        style={option?.color ? { backgroundColor: option.color } : undefined}
      />
      <span className="truncate">{option?.label ?? status}</span>
    </span>
  );
}

/** The status as a badge tinted with its PMS color, like the dashboard's status column. */
export function PmsStatusBadge({
  status,
  options,
}: {
  status: string;
  options: PmsStatusOption[] | undefined;
}) {
  const option = options?.find((entry) => entry.value === status);
  return (
    <Badge
      variant={option?.color ? "label" : "secondary"}
      className="max-w-full shrink"
      style={option?.color ? ({ "--label": option.color } as CSSProperties) : undefined}
    >
      <span className="truncate">{option?.label ?? status}</span>
    </Badge>
  );
}
