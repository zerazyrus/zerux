import type { AuthClientMetadata, AuthConnectDevice } from "@zerux/contracts/auth";
import { type M, msg } from "gt-react";

/** How a device describes itself. It can say anything, so the number is what to trust. */
export function describeDevice(client: AuthClientMetadata | undefined, m: M): string {
  const bits = [client?.label, client?.os, client?.browser, client?.ipAddress].filter(
    (value): value is string => typeof value === "string" && value.length > 0,
  );
  return bits.length > 0 ? [...new Set(bits)].join(" · ") : m(msg("Unknown device"));
}

export const deviceName = (client: AuthClientMetadata | undefined, m: M): string =>
  client?.label ?? client?.os ?? client?.browser ?? m(msg("this device"));

/**
 * The devices that came after `seenThrough`, a time on the computer's clock. A window that never
 * looked starts from the newest, so what was there before is not announced.
 */
export function unseenDevices(
  devices: ReadonlyArray<AuthConnectDevice>,
  seenThrough: number | undefined,
): { readonly unseen: ReadonlyArray<AuthConnectDevice>; readonly newest: number } {
  const newest = Math.max(0, ...devices.map((device) => device.approvedAt.epochMilliseconds));
  if (seenThrough === undefined) return { unseen: [], newest };
  return {
    unseen: devices.filter((device) => device.approvedAt.epochMilliseconds > seenThrough),
    newest: Math.max(seenThrough, newest),
  };
}
