export interface SshHostDraft {
  label: string;
  /** A name, an alias, `user@host:port` or an `ssh://` address. */
  host: string;
  port: string;
  username: string;
  identityFile: string;
}

export const EMPTY_SSH_HOST: SshHostDraft = {
  label: "",
  host: "",
  port: "22",
  username: "",
  identityFile: "",
};

function parsePort(text: string): number | null {
  const port = /^\d+$/.test(text) ? Number(text) : 0;
  return port >= 1 && port <= 65535 ? port : null;
}

function decoded(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/**
 * Moves the user and port typed into the host field to their own fields. What those fields
 * already say wins. A host whose port cannot be read stays as typed.
 */
export function spreadSshHost(draft: SshHostDraft): SshHostDraft {
  const typed = draft.host.trim();
  const isUrl = /^ssh:\/\//i.test(typed);
  const address = isUrl ? typed.slice("ssh://".length).replace(/[/?#].*$/, "") : typed;
  const at = address.lastIndexOf("@");
  const user = at > 0 ? address.slice(0, at).trim() : "";
  const place = address.slice(at > 0 ? at + 1 : 0).trim();
  // An IPv6 address has colons of its own, so its port needs brackets around the rest.
  const [, bracketed, plain, port] = /^(?:\[([^\]]+)\]|([^:]+))(?::(.*))?$/.exec(place) ?? [];
  const portNumber = port === undefined ? null : parsePort(port);
  if (port !== undefined && portNumber === null) return draft;
  const defaultPort = ["", "22"].includes(draft.port.trim());
  return {
    ...draft,
    host: bracketed ?? plain ?? place,
    username: draft.username.trim() || (isUrl ? decoded(user) : user),
    port: portNumber !== null && defaultPort ? String(portNumber) : draft.port,
  };
}

/** The host's port, or null when it is none. */
export const sshHostPort = ({ host, port }: SshHostDraft): number | null =>
  // `spreadSshHost` leaves an address as typed when it cannot read its port.
  /^ssh:|\[|^[^:]*:[^:]*$/i.test(host) ? null : parsePort(port.trim() || "22");

export function defaultSshLabel(host: string, port: number, username: string): string {
  const endpoint = port === 22 ? host : `${host.includes(":") ? `[${host}]` : host}:${port}`;
  return username ? `${username}@${endpoint}` : endpoint;
}
