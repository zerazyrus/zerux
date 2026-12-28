import { errorDisplayMessage } from "@zerux/client-runtime/errors";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@zerux/client-runtime/state/runtime";
import type { EnvironmentThreadShell } from "@zerux/client-runtime/state/shell";
import {
  limitRecoveryOwnsSnooze,
  threadLimitNoticeResetAt,
} from "@zerux/client-runtime/state/thread-execution";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT, useMessages } from "gt-react-native";
import { useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import * as Dialog from "../../components/ui/Dialog";
import { useFormattingLocale } from "../../i18n/formattingLocale";
import { useDeadlinePassed, useNowAfter } from "../../lib/clock";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";

function epochMs(isoDate: string | null | undefined): number | null {
  const parsed = isoDate ? Date.parse(isoDate) : Number.NaN;
  return Number.isFinite(parsed) ? parsed : null;
}

function formatResetTime(timeMs: number, nowMs: number, locale: string): string {
  const date = new Date(timeMs);
  const time = { hour: "numeric", minute: "2-digit" } as const;
  return date.toDateString() === new Date(nowMs).toDateString()
    ? date.toLocaleTimeString(locale, time)
    : date.toLocaleString(locale, { month: "short", day: "numeric", ...time });
}

/** Shown while a usage limit holds the thread's latest run. */
export function UsageLimitRecoveryCard(props: {
  readonly thread: EnvironmentThreadShell;
  readonly environmentId: EnvironmentId;
  readonly canOperateThread: boolean;
}) {
  const gt = useGT();
  const messages = useMessages();
  const locale = useFormattingLocale();
  const { thread } = props;
  const { latestRun, runtime, snoozedUntil } = thread;
  const recovery = thread.limitRecovery ?? null;
  const [pendingAction, setPendingAction] = useState<"resume" | "snooze" | null>(null);
  const updateMetadata = useAtomCommand(threadEnvironment.updateMetadata, {
    reportFailure: false,
  });
  const snoozedUntilMs = epochMs(snoozedUntil);
  const nowMs = useNowAfter(snoozedUntilMs);
  const resetAt = threadLimitNoticeResetAt(thread, nowMs) ?? null;
  const resetAtMs = epochMs(resetAt);
  const resetPassed = useDeadlinePassed(resetAtMs);

  const runId = latestRun?.runId;
  const stoppedAt = latestRun?.completedAt ?? latestRun?.requestedAt ?? thread.updatedAt;
  // The server refuses recovery changes while a request is pending.
  const canSchedule =
    thread.settledOverride !== "settled" &&
    !thread.hasPendingApprovals &&
    !thread.hasPendingUserInput &&
    resetAtMs !== null &&
    resetAtMs > Date.parse(stoppedAt);
  const scheduled =
    recovery !== null &&
    recovery.runId === runId &&
    recovery.resetAt === resetAt &&
    recovery.autoResume;
  const resumes = canSchedule && scheduled;
  // A resume waits for a snooze that outlasts the reset.
  const resumesAtMs =
    resumes && resetAtMs !== null && snoozedUntilMs !== null
      ? Math.max(snoozedUntilMs, resetAtMs)
      : resetAtMs;
  const resumePassed = useDeadlinePassed(resumesAtMs);

  if (
    runId === undefined ||
    runtime?.status !== "failed" ||
    runtime.lastErrorClass !== "usage_limit"
  ) {
    return null;
  }

  // The snooze time stays set after the thread wakes, so a passed reset ends the snooze.
  const snoozed =
    limitRecoveryOwnsSnooze({ runId, resetAt, recovery, snoozedUntil }) && !resetPassed;
  const isRetry = resetAt !== (runtime.usageLimitResetAt ?? null);
  const description = (() => {
    if (isRetry && resumePassed) return gt`Waiting to retry`;
    if (resetAtMs === null) return gt`Reset time unavailable; retry manually`;
    if (resumes && !resumePassed && resumesAtMs !== null) {
      return gt`Resumes ${{ time: formatResetTime(resumesAtMs, nowMs, locale) }}`;
    }
    const time = formatResetTime(resetAtMs, nowMs, locale);
    return resetPassed ? gt`Reset ${{ time }}` : gt`Resets ${{ time }}`;
  })();

  const toggle = async (action: "resume" | "snooze") => {
    if (resetAt === null || resetAtMs === null) return;
    const failureTitle =
      action === "resume" ? gt`Could not change auto-resume` : gt`Could not snooze thread`;
    // The deadline timer can lag after the app was suspended.
    if (action === "snooze" && !snoozed && resetAtMs <= Date.now()) {
      Dialog.alert(failureTitle, gt`The reset time has passed. Retry the thread manually.`);
      return;
    }
    setPendingAction(action);
    const result = await updateMetadata({
      environmentId: props.environmentId,
      input: {
        threadId: thread.id,
        limitRecovery: {
          runId,
          resetAt,
          ...(action === "resume" ? { autoResume: !scheduled } : { snooze: !snoozed }),
        },
      },
    });
    setPendingAction(null);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      Dialog.alert(
        failureTitle,
        errorDisplayMessage(squashAtomCommandFailure(result), messages) ?? gt`An error occurred.`,
      );
    }
  };

  const disabled = !props.canOperateThread || pendingAction !== null;
  return (
    <View className="shrink-0 px-4 pb-3">
      <View className="gap-2.5 rounded-[20px] border border-warning-border bg-warning p-4">
        <View className="gap-0.5">
          <Text className="font-zerux-semibold text-base text-warning-foreground">
            {gt`Usage limit reached`}
          </Text>
          <Text textRole="footnote" className="text-warning-foreground">
            {description}
          </Text>
        </View>
        {canSchedule ? (
          <View className="flex-row flex-wrap gap-2">
            <Button
              size="compact"
              label={
                pendingAction === "resume"
                  ? gt`Saving...`
                  : scheduled
                    ? gt`Cancel auto-resume`
                    : resetPassed
                      ? gt`Resume now`
                      : gt`Resume at reset`
              }
              disabled={disabled}
              onPress={() => void toggle("resume")}
            />
            <Button
              size="compact"
              label={
                pendingAction === "snooze"
                  ? gt`Saving...`
                  : snoozed
                    ? gt`Wake now`
                    : gt`Snooze until reset`
              }
              disabled={disabled || (!snoozed && resetPassed)}
              onPress={() => void toggle("snooze")}
            />
          </View>
        ) : null}
      </View>
    </View>
  );
}
