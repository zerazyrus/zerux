import { toServerClock } from "@zerux/client-runtime/clock";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { formatWholeSecondsDuration } from "@zerux/shared/orchestrationTimingCopy";
import type { M } from "gt-react";

export function formatWorkingTimerNow(
  startIso: string,
  environmentId: EnvironmentId,
  m: M,
): string {
  const startedAtMs = Date.parse(startIso);
  return formatWholeSecondsDuration(toServerClock(environmentId, Date.now()) - startedAtMs, m);
}
