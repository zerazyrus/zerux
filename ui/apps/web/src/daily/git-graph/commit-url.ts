/** The page of a commit on the site a git remote lives on; null for a remote without one. */
export function commitUrl(remoteUrl: string, sha: string): string | null {
  const remote = remoteUrl.trim();
  const scp = /^(?:[^@/:]+@)?([^:/\s]+):(?!\/\/)([^\s]+)$/.exec(remote);
  let host = scp?.[1];
  let path = scp?.[2];
  if (!scp) {
    if (!URL.canParse(remote)) return null;
    const url = new URL(remote);
    if (!["git:", "http:", "https:", "ssh:"].includes(url.protocol)) return null;
    // The port of a web address is part of it; the port of an SSH address is not.
    host = url.protocol.startsWith("http") ? url.host : url.hostname;
    path = url.pathname;
  }
  const parts = (path ?? "")
    .replace(/\/+$/, "")
    .replace(/\.git$/i, "")
    .split("/")
    .filter(Boolean);
  if (!host?.includes(".") || parts.length < 2) return null;
  const page = host.includes("gitlab")
    ? "-/commit"
    : host.includes("bitbucket")
      ? "commits"
      : "commit";
  const scheme = /^http:/i.test(remote) ? "http" : "https";
  return `${scheme}://${host}/${parts.join("/")}/${page}/${sha}`;
}
