export interface GitHistoryItemRef {
  id: string;
  name: string;
  revision?: string;
  category?: "branches" | "remote branches" | "tags" | "commits";
}

export interface GitHistoryItem {
  id: string;
  parentIds: string[];
  subject: string;
  message: string;
  author?: string;
  authorEmail?: string;
  /** Epoch milliseconds. */
  timestamp?: number | null;
  references?: GitHistoryItemRef[];
}

/** A file a commit changed against its first parent. */
export interface GitCommitFile {
  path: string;
  oldPath?: string;
  status: "added" | "deleted" | "renamed" | "modified";
  added?: number;
  removed?: number;
}

export type GitCommitFilesState =
  | { status: "loading" }
  | { status: "ready"; entries: GitCommitFile[] }
  | { status: "error"; error: string };

/** `origin/main` as its remote and its branch. */
export function splitRemoteBranchName(
  name: string,
): { remoteName: string; branchName: string } | null {
  const slash = name.indexOf("/");
  if (slash <= 0 || slash === name.length - 1) return null;
  return { remoteName: name.slice(0, slash), branchName: name.slice(slash + 1) };
}
