import * as DateTime from "effect/DateTime";

export function nextLocalHour(now: number): Date {
  const next = DateTime.toDate(DateTime.makeUnsafe(now));
  const offset = next.getTimezoneOffset();
  next.setHours(next.getHours() + 1, 0, 0, 0);
  // A repeated local hour can resolve to its earlier, already past occurrence.
  if (next.getTime() <= now) {
    next.setUTCMinutes(next.getUTCMinutes() + offset - next.getTimezoneOffset());
  }
  // A partial-hour DST gap can normalize a nonexistent 02:00 to 02:30.
  if (next.getMinutes() !== 0) next.setMinutes(60, 0, 0);
  return next;
}

const zoneNameFormats = new Map<string, Intl.DateTimeFormat>();

/**
 * Short label for the server zone a fixed-time schedule runs in. With a run time it names
 * that instant's offset (PST/PDT); without one it uses the generic name (PT).
 */
export function scheduleTimeZoneLabel(
  timeZone: string | undefined,
  runAt?: string | null,
): string | undefined {
  if (timeZone === undefined) return undefined;
  if (timeZone === "Etc/UTC" || timeZone === "UTC" || timeZone === "GMT") return "UTC";
  const timeZoneName = runAt ? "short" : "shortGeneric";
  const key = `${timeZoneName} ${timeZone}`;
  try {
    let format = zoneNameFormats.get(key);
    if (format === undefined) {
      format = new Intl.DateTimeFormat("en-US", { timeZone, timeZoneName });
      zoneNameFormats.set(key, format);
    }
    const parts = format.formatToParts(
      runAt ? DateTime.toEpochMillis(DateTime.makeUnsafe(runAt)) : undefined,
    );
    const zone = parts.findIndex((part) => part.type === "timeZoneName");
    if (zone < 0) return undefined;
    // The name comes last, and Hermes cuts "GMT+7" into "GMT" and what follows it.
    return parts
      .slice(zone)
      .map((part) => part.value)
      .join("");
  } catch {
    return undefined;
  }
}
