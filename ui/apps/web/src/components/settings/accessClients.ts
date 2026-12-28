import type {
  AuthAccessSnapshot,
  AuthClientMetadata,
  AuthClientSession,
  AuthConnectDevice,
  AuthPairingLink,
} from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { EnvironmentMachineKind } from "@zerux/contracts/environment";
import { formatRelativeTimeLabel } from "@zerux/client-runtime/relative-time";
import * as DateTime from "effect/DateTime";
import { type M, msg } from "gt-react";

/** A connected computer, with everything it lets in. */
export interface AccessComputer {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly machine: EnvironmentMachineKind;
  /** Where another device opens the computer; null while nothing outside reaches it. */
  readonly address: string | null;
  readonly approvalRequired: boolean;
  /** Null until the computer has said. */
  readonly access: AuthAccessSnapshot | null;
}

/** What one computer knows of a client. */
export interface ClientPlace {
  readonly computer: AccessComputer;
  readonly session: AuthClientSession | null;
  /** Lets a device of the account in even while it has no session. */
  readonly device: AuthConnectDevice | null;
}

export interface ClientRow {
  readonly key: string;
  /** "request": waits to be let in. "link": a pairing link nobody has used yet. */
  readonly kind: "self" | "device" | "session" | "request" | "link";
  readonly name: string;
  readonly deviceType: AuthClientMetadata["deviceType"];
  readonly places: ReadonlyArray<ClientPlace>;
  readonly link: AuthPairingLink | null;
}

export const runsOn = (client: AuthClientMetadata) =>
  [client.os, client.browser].filter(Boolean).join(" · ");

const clientName = (client: AuthClientMetadata | undefined, m: M) =>
  client?.label ?? ((client && runsOn(client)) || m(msg("Unknown device")));

/** The window on the computer itself could not sign in again before a restart. */
export const canRevoke = ({ session, device }: ClientPlace) =>
  session === null ? device !== null : !session.current && session.subject !== "desktop";

export const isOfAccount = ({ session, device }: ClientPlace) =>
  device !== null || session?.subject === "cloud-connect";

/**
 * Every client once: this device, the others of the account, then what paired by a code, and the
 * open links. Only a device of the account is known to be the same one on several computers.
 */
export function buildClientRows(computers: ReadonlyArray<AccessComputer>, m: M): ClientRow[] {
  const clients = new Map<string, { kind: "self" | "device" | "session"; places: ClientPlace[] }>();
  const requests: ClientRow[] = [];
  const links: ClientRow[] = [];
  for (const computer of computers) {
    const { access } = computer;
    if (access === null) continue;
    const devices = new Map(access.connectDevices?.map((one) => [one.proofKeyThumbprint, one]));
    const add = (
      key: string,
      kind: "self" | "device" | "session",
      place: Omit<ClientPlace, "computer">,
    ) => {
      const client = clients.get(key) ?? { kind, places: [] };
      client.places.push({ computer, ...place });
      clients.set(key, client);
    };
    for (const session of access.clientSessions) {
      const id = session.proofKeyThumbprint;
      const device = (id === undefined ? undefined : devices.get(id)) ?? null;
      if (id !== undefined) devices.delete(id);
      if (session.current) add("self", "self", { session, device });
      else if (id !== undefined) add(`device:${id}`, "device", { session, device });
      else add(`session:${session.sessionId}`, "session", { session, device });
    }
    for (const [id, device] of devices) add(`device:${id}`, "device", { session: null, device });
    for (const link of access.pairingLinks) {
      const request = link.connectDeviceRequest;
      const place = { computer, session: null, device: null };
      (request ? requests : links).push({
        key: `link:${link.id}`,
        kind: request ? "request" : "link",
        name: request ? clientName(request.client, m) : (link.label ?? m(msg("Pairing link"))),
        deviceType: request?.client?.deviceType ?? "unknown",
        places: [place],
        link,
      });
    }
  }
  const rows = [...clients].map(([key, { kind, places }]): ClientRow => {
    const { session, device } = places[0]!;
    const client = session?.client ?? device?.client;
    return {
      key,
      kind,
      name: clientName(client, m),
      deviceType: client?.deviceType ?? "unknown",
      places,
      link: null,
    };
  });
  const of = (kind: ClientRow["kind"]) => rows.filter((row) => row.kind === kind);
  return [...requests, ...of("self"), ...of("device"), ...of("session"), ...links];
}

export const isLive = ({ session }: ClientPlace) =>
  session !== null && (session.current || session.connected);

/** When a client last used a computer, or that it may without ever having. */
export function placeState(place: ClientPlace, nowMs: number, m: M): string {
  if (isLive(place)) return m(msg({ context: "a client is connected" })`Now`);
  const last = place.session?.lastConnectedAt;
  return last ? formatRelativeTimeLabel(DateTime.formatIso(last), m, nowMs) : m(msg("Can connect"));
}
