import type { PreparedConnection } from "@zerux/client-runtime/connection";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { isLoopbackHost } from "@zerux/shared/preview";
import { readPreparedConnection } from "../../state/session";
import { hasDesktop } from "../../env";

/**
 * Whether the server runs on this client's machine. An SSH tunnel also gives a loopback URL, but
 * only for the forwarded API port, so the provider's callback port on the remote stays unreachable.
 */
export const isLocalConnection = (connection: PreparedConnection | null) =>
  connection !== null &&
  connection.target._tag !== "SshConnectionTarget" &&
  isLoopbackHost(new URL(connection.httpBaseUrl).hostname);

const isLocalEnvironment = (environmentId: EnvironmentId) =>
  isLocalConnection(readPreparedConnection(environmentId));

/**
 * Where a provider's sign-in should send its callback: `server` when this client runs on the
 * server's own machine, so the vendor's page can reach the server's localhost, and `client`
 * otherwise. Read when the sign-in starts, not at render, because a Set up can start a sign-in
 * minutes after the click once an install finishes.
 */
export function readProviderAuthCallbackMode(environmentId: EnvironmentId): "server" | "client" {
  return isLocalEnvironment(environmentId) ? "server" : "client";
}

// A loopback server can receive the provider's callback itself, unless the
// desktop shell offers to catch it on the client.
export const prefersClientCallback = (local: boolean) =>
  !local || hasDesktop("receiveProviderAuthCallback");

/**
 * How a Codex sign-in started now reaches the provider. The desktop shell catches that callback
 * itself.
 */
export function readCodexSignInRouting(environmentId: EnvironmentId) {
  const clientCallback = prefersClientCallback(isLocalEnvironment(environmentId));
  return {
    clientCallback,
    remoteWeb: clientCallback && !hasDesktop("receiveProviderAuthCallback"),
  };
}
