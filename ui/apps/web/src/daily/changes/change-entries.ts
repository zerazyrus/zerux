export type ChangeArea = "staged" | "unstaged" | "untracked" | "conflicted";

export interface ChangeEntry {
  /** Relative to the repository's root, like `oldPath`. */
  readonly path: string;
  readonly area: ChangeArea;
  readonly status:
    | "modified"
    | "added"
    | "deleted"
    | "renamed"
    | "copied"
    | "untracked"
    | "conflicted";
  readonly oldPath?: string;
  readonly added?: number;
  readonly removed?: number;
}

export interface ChangesStatus {
  readonly branch: string | null;
  readonly head: string | null;
  readonly upstream: string | null;
  readonly ahead: number | null;
  readonly behind: number | null;
  readonly root: string;
  readonly operation: "merge" | "rebase" | "cherry-pick" | "revert" | null;
  readonly entries: readonly ChangeEntry[];
}

export const CHANGE_AREAS: readonly ChangeArea[] = [
  "conflicted",
  "staged",
  "unstaged",
  "untracked",
];

export const STATUS_LETTERS: Record<ChangeEntry["status"], string> = {
  modified: "M",
  added: "A",
  deleted: "D",
  renamed: "R",
  copied: "C",
  untracked: "U",
  conflicted: "!",
};

export const STATUS_COLORS: Record<ChangeEntry["status"], string> = {
  modified: "var(--warning-foreground)",
  added: "var(--diff-addition-foreground)",
  deleted: "var(--diff-deletion-foreground)",
  renamed: "var(--info-foreground)",
  copied: "var(--diff-addition-foreground)",
  untracked: "var(--diff-addition-foreground)",
  conflicted: "var(--diff-deletion-foreground)",
};

export function entryKey(entry: ChangeEntry): string {
  return `${entry.area}::${entry.path}`;
}

export function fileName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

export function folderOf(path: string): string {
  return path.slice(0, Math.max(0, path.lastIndexOf("/")));
}

/** The names git needs to move an entry in or out of the index: a rename has two. */
export function indexPaths(entries: readonly ChangeEntry[]): string[] {
  return entries.flatMap((entry) =>
    entry.status === "renamed" && entry.oldPath ? [entry.path, entry.oldPath] : [entry.path],
  );
}

/** Whether discarding removes the file rather than restoring an earlier version of it. */
export function discardDeletes(entry: ChangeEntry): boolean {
  return entry.area === "untracked";
}

const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

export function compareNames(a: string, b: string): number {
  return byName.compare(a, b) || (a < b ? -1 : a > b ? 1 : 0);
}

export interface ChangeSection {
  readonly area: ChangeArea;
  readonly entries: readonly ChangeEntry[];
}

/** The sections that have files, each by path. */
export function changeSections(entries: readonly ChangeEntry[], filter: string): ChangeSection[] {
  const needle = filter.trim().toLowerCase();
  return CHANGE_AREAS.map((area) => ({
    area,
    entries: entries
      .filter((entry) => entry.area === area && entry.path.toLowerCase().includes(needle))
      .sort((a, b) => compareNames(a.path, b.path)),
  })).filter((section) => section.entries.length > 0);
}

export type ChangeRow =
  | { readonly type: "file"; readonly entry: ChangeEntry; readonly depth: number }
  | {
      readonly type: "folder";
      readonly key: string;
      readonly name: string;
      readonly depth: number;
      readonly entries: readonly ChangeEntry[];
    };

interface Folder {
  readonly folders: Map<string, Folder>;
  readonly files: ChangeEntry[];
}

function filesUnder(folder: Folder): ChangeEntry[] {
  return [...[...folder.folders.values()].flatMap(filesUnder), ...folder.files];
}

/** A section's rows as a tree. A folder holding only another folder shares its row. */
export function treeRows(section: ChangeSection, collapsed: ReadonlySet<string>): ChangeRow[] {
  const root: Folder = { folders: new Map(), files: [] };
  for (const entry of section.entries) {
    let at = root;
    for (const name of entry.path.split("/").slice(0, -1)) {
      let next = at.folders.get(name);
      if (!next) at.folders.set(name, (next = { folders: new Map(), files: [] }));
      at = next;
    }
    at.files.push(entry);
  }
  const rows: ChangeRow[] = [];
  const walk = (folder: Folder, path: string, depth: number) => {
    for (const [first, child] of [...folder.folders].sort(([a], [b]) => compareNames(a, b))) {
      let [name, at] = [first, child];
      while (at.files.length === 0 && at.folders.size === 1) {
        const [[inner, only]] = [...at.folders] as [[string, Folder]];
        name = `${name}/${inner}`;
        at = only;
      }
      const full = path ? `${path}/${name}` : name;
      const key = `${section.area}::${full}`;
      rows.push({ type: "folder", key, name, depth, entries: filesUnder(at) });
      if (!collapsed.has(key)) walk(at, full, depth + 1);
    }
    for (const entry of folder.files) rows.push({ type: "file", entry, depth });
  };
  walk(root, "", 0);
  return rows;
}
