import { mSource, msg } from "gt-react";

import type { MessageResolver } from "../../i18n/messages";
import { formatFixed } from "../../lib/formatBytes";

const processNameGraphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

export function formatDiagnosticsDuration(value: number): string {
  const milliseconds = Math.round(value);
  if (milliseconds < 1_000) return `${formatFixed(milliseconds, 0)} ms`;
  const digits = value >= 10_000 ? 1 : 2;
  const seconds = Number((value / 1_000).toFixed(digits));
  return `${formatFixed(seconds, Number.isInteger(seconds) ? 0 : digits)} s`;
}

export function formatProcessName({
  command,
  name,
}: {
  readonly command: string;
  readonly name?: string;
}): string {
  if (name) return name;
  const firstToken = command.trim().split(/\s+/)[0];
  if (!firstToken) return command;
  const normalized = firstToken.replace(/^['"]|['"]$/g, "");
  const segments = normalized.split(/[\\/]/).filter(Boolean);
  return segments.at(-1) ?? normalized;
}

export function formatShortProcessName(process: {
  readonly command: string;
  readonly name?: string;
}): string {
  const name = formatProcessName(process);
  if (name.length <= 42) return name;
  const end = processNameGraphemes.segment(name).containing(39)?.index ?? 39;
  return `${name.slice(0, end)}...`;
}

export function formatCpuPercent(value: number): string {
  // Round like toFixed first: ICU rounds ties such as 0.15 up to 0.2.
  return formatFixed(Number(value.toFixed(1)), 1);
}

export function formatCpuTime(seconds: number, resolve: MessageResolver = mSource): string {
  const format = (value: number, digits: number) =>
    formatFixed(value, Number.isInteger(value) ? 0 : digits);
  // Pick the unit after rounding so 59.97 seconds never renders as "60s".
  const secondDigits = seconds >= 10 ? 1 : 2;
  const shortSeconds = Number(seconds.toFixed(secondDigits));
  if (shortSeconds < 60) {
    return resolve(
      msg({ context: "CPU time in seconds" })`${{ value: format(shortSeconds, secondDigits) }}s`,
    );
  }
  const minutes = seconds / 60;
  const minuteDigits = minutes >= 10 ? 1 : 2;
  const shortMinutes = Number(minutes.toFixed(minuteDigits));
  if (shortMinutes < 60) {
    return resolve(
      msg({ context: "CPU time in minutes" })`${{ value: format(shortMinutes, minuteDigits) }}m`,
    );
  }
  return resolve(
    msg({
      context: "CPU time in hours",
    })`${{ value: format(Number((seconds / 3_600).toFixed(2)), 2) }}h`,
  );
}

export function formatHistoryWindowLabel(
  windowMs: number,
  resolve: MessageResolver = mSource,
): string {
  const minutes = Math.round(windowMs / 60_000);
  const hours = Math.round(minutes / 60);
  return minutes < 60
    ? resolve(msg({ context: "diagnostics history period in minutes" })`${{ value: minutes }}m`)
    : resolve(msg({ context: "diagnostics history period in hours" })`${{ value: hours }}h`);
}
