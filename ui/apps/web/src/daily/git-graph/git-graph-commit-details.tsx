import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { FileText, Folder, Loader2, X } from "lucide-react";
import type { GitCommitFile, GitCommitFilesState, GitHistoryItem } from "./git-history-types";
import { openUrl } from "../open-url";
import type { GitGraphLaneRef } from "./git-graph-layout";
import { GitGraphLanesThrough } from "./git-graph-lanes-svg";
import { GitGraphIssueText } from "./git-graph-issue-text";
import type { GitGraphIssueLinking } from "./git-graph-types";

type TreeNode = {
  name: string;
  path: string;
  folders: Map<string, TreeNode>;
  files: GitCommitFile[];
};

function buildTree(entries: readonly GitCommitFile[]): TreeNode {
  const root: TreeNode = { name: "", path: "", folders: new Map(), files: [] };
  for (const entry of entries) {
    const parts = entry.path.split("/");
    let node = root;
    for (const part of parts.slice(0, -1)) {
      const path = node.path ? `${node.path}/${part}` : part;
      let next = node.folders.get(part);
      if (!next) {
        next = { name: part, path, folders: new Map(), files: [] };
        node.folders.set(part, next);
      }
      node = next;
    }
    node.files.push(entry);
  }
  return root;
}

const STATUS_COLOR: Record<string, string> = {
  added: "text-emerald-500",
  deleted: "text-red-500 line-through",
  renamed: "text-sky-500",
};

function TreeLevel({
  node,
  depth,
  onOpenFile,
}: {
  node: TreeNode;
  depth: number;
  onOpenFile: (entry: GitCommitFile) => void;
}) {
  const folders = [...node.folders.values()].sort((a, b) => a.name.localeCompare(b.name));
  const files = [...node.files].sort((a, b) => a.path.localeCompare(b.path));
  return (
    <>
      {folders.map((folder) => (
        <div key={folder.path}>
          <div className="flex h-6 items-center gap-1.5" style={{ paddingLeft: depth * 16 }}>
            <Folder className="size-3.5 shrink-0 text-muted-foreground" />
            <span>{folder.name}</span>
          </div>
          <TreeLevel node={folder} depth={depth + 1} onOpenFile={onOpenFile} />
        </div>
      ))}
      {files.map((entry) => (
        <button
          key={entry.path}
          type="button"
          data-testid="git-graph-commit-file"
          className="flex h-6 w-full min-w-0 items-center gap-1.5 text-left"
          style={{ paddingLeft: depth * 16 }}
          title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}
          onClick={() => onOpenFile(entry)}
        >
          <FileText className="size-3.5 shrink-0 text-muted-foreground" />
          <span
            className={`truncate text-sky-400 hover:underline ${STATUS_COLOR[entry.status] ?? ""}`}
          >
            {entry.path.split("/").pop()}
          </span>
          {entry.added !== undefined || entry.removed !== undefined ? (
            <span className="shrink-0 tabular-nums text-muted-foreground">
              (<span className="text-emerald-500">+{entry.added ?? 0}</span>
              {" | "}
              <span className="text-red-500">-{entry.removed ?? 0}</span>)
            </span>
          ) : null}
        </button>
      ))}
    </>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div>
      <span className="font-bold">{label}: </span>
      {children}
    </div>
  );
}

/** A commit opened in place: facts on the left, changed-file tree on the right. */
export function GitGraphCommitDetails({
  item,
  files,
  lanes,
  graphWidth,
  onOpenFile,
  onSelectCommit,
  onClose,
  issueLinking,
}: {
  item: GitHistoryItem;
  files: GitCommitFilesState;
  lanes: readonly GitGraphLaneRef[];
  graphWidth: number;
  /** Shows one of a commit's files, from which the others can be stepped through. */
  onOpenFile: (entries: readonly GitCommitFile[], index: number) => void;
  onSelectCommit: (id: string) => void;
  onClose: () => void;
  issueLinking: GitGraphIssueLinking | null;
}) {
  const gt = useGT();
  const tree = files.status === "ready" ? buildTree(files.entries) : null;
  return (
    <div
      className="relative border-y border-border bg-muted/40"
      data-testid="git-graph-commit-details"
    >
      <GitGraphLanesThrough lanes={lanes} width={graphWidth} />
      <div
        className="grid min-h-40 border-l border-border @lg/graph:grid-cols-2"
        style={{ marginLeft: graphWidth }}
      >
        <div className="select-text min-w-0 space-y-0.5 overflow-auto p-3 leading-6 wrap-anywhere">
          <Field label={gt({ context: "a git commit" })`Commit`}>{item.id}</Field>
          {item.parentIds.length > 0 ? (
            <Field label={gt`Parents`}>
              {item.parentIds.map((parent, index) => (
                <span key={parent}>
                  {index > 0 ? ", " : null}
                  <button
                    type="button"
                    className="inline text-left break-all text-sky-400 hover:underline"
                    onClick={() => onSelectCommit(parent)}
                  >
                    {parent}
                  </button>
                </span>
              ))}
            </Field>
          ) : null}
          <Field label={gt`Author`}>
            {item.author}
            {item.authorEmail ? (
              <>
                {" <"}
                <a
                  className="text-sky-400 hover:underline"
                  href={`mailto:${item.authorEmail}`}
                  onClick={(event) => {
                    event.preventDefault();
                    openUrl(`mailto:${item.authorEmail}`);
                  }}
                >
                  {item.authorEmail}
                </a>
                {">"}
              </>
            ) : null}
          </Field>
          {item.timestamp ? (
            <Field label={gt`Date`}>{new Date(item.timestamp).toString()}</Field>
          ) : null}
          <pre className="whitespace-pre-wrap pt-3 font-sans">
            <GitGraphIssueText text={item.message.trim()} linking={issueLinking} />
          </pre>
        </div>
        <div className="max-h-80 min-w-0 overflow-auto border-border py-2 not-@lg/graph:border-t @lg/graph:border-l pl-3 pr-9">
          {files.status === "loading" ? (
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          ) : files.status === "error" ? (
            <div className="text-destructive">{files.error}</div>
          ) : tree ? (
            <>
              <TreeLevel
                node={tree}
                depth={0}
                onOpenFile={(entry) => onOpenFile(files.entries, files.entries.indexOf(entry))}
              />
              {files.entries.length > 1 ? (
                <button
                  type="button"
                  className="mt-2 text-sky-400 hover:underline"
                  onClick={() => onOpenFile(files.entries, 0)}
                >
                  {gt`Open all changes together`}
                </button>
              ) : null}
            </>
          ) : null}
        </div>
      </div>
      <button
        type="button"
        aria-label={gt`Close commit details`}
        className="absolute right-2 top-2 rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
        onClick={onClose}
      >
        <X className="size-4" />
      </button>
    </div>
  );
}
