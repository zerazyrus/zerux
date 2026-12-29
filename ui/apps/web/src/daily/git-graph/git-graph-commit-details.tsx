import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { X } from "lucide-react";

import { PierreEntryIcon } from "~/components/chat/PierreEntryIcon";
import { Button, InlineButton } from "~/components/ui/button";
import { Spinner } from "~/components/ui/spinner";
import { useTheme } from "~/hooks/useTheme";
import { DiffLineCounts } from "../changes/DiffLineCounts";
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
  added: "text-diff-addition-foreground",
  deleted: "text-diff-deletion-foreground line-through",
  renamed: "text-info-foreground",
};
const INDENT = 12;
const ROW_PADDING = 8;

function TreeLevel({
  node,
  depth,
  onOpenFile,
}: {
  node: TreeNode;
  depth: number;
  onOpenFile: (entry: GitCommitFile) => void;
}) {
  const { resolvedTheme } = useTheme();
  const folders = [...node.folders.values()].sort((a, b) => a.name.localeCompare(b.name));
  const files = [...node.files].sort((a, b) => a.path.localeCompare(b.path));
  return (
    <>
      {folders.map((folder) => (
        <div key={folder.path}>
          <div
            className="flex h-7 items-center gap-1.5 text-muted-foreground"
            style={{ paddingLeft: depth * INDENT + ROW_PADDING }}
          >
            <PierreEntryIcon
              pathValue={folder.path}
              kind="directory"
              theme={resolvedTheme}
              className="size-3.5"
            />
            <span className="min-w-0 truncate">{folder.name}</span>
          </div>
          <TreeLevel node={folder} depth={depth + 1} onOpenFile={onOpenFile} />
        </div>
      ))}
      {files.map((entry) => (
        <button
          key={entry.path}
          type="button"
          data-testid="git-graph-commit-file"
          className="flex h-7 w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md pr-2 text-left outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          style={{ paddingLeft: depth * INDENT + ROW_PADDING }}
          title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}
          onClick={() => onOpenFile(entry)}
        >
          <PierreEntryIcon
            pathValue={entry.path}
            kind="file"
            theme={resolvedTheme}
            className="size-3.5"
          />
          <span className={`min-w-0 flex-1 truncate ${STATUS_COLOR[entry.status] ?? ""}`}>
            {entry.path.split("/").pop()}
          </span>
          <DiffLineCounts added={entry.added} removed={entry.removed} />
        </button>
      ))}
    </>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </>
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
      className="relative border-y border-border/60 bg-card/40 text-xs"
      data-testid="git-graph-commit-details"
    >
      <GitGraphLanesThrough lanes={lanes} width={graphWidth} />
      <div
        className="grid min-h-40 border-l border-border/60 @lg/graph:grid-cols-2"
        style={{ marginLeft: graphWidth }}
      >
        <div className="min-w-0 overflow-auto p-3 pr-9 wrap-anywhere select-text @lg/graph:pr-3">
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
            <Field label={gt({ context: "a git commit" })`Commit`}>
              <span className="font-mono">{item.id}</span>
            </Field>
            {item.parentIds.length > 0 ? (
              <Field label={gt`Parents`}>
                {item.parentIds.map((parent) => (
                  <InlineButton
                    key={parent}
                    className="shrink font-mono font-normal break-all text-info-foreground [--inline-button-text-align:start] [--inline-button-white-space:normal]"
                    onClick={() => onSelectCommit(parent)}
                  >
                    {parent}
                  </InlineButton>
                ))}
              </Field>
            ) : null}
            <Field label={gt`Author`}>
              {item.author}
              {item.authorEmail ? (
                <>
                  {" <"}
                  <a
                    className="text-info-foreground underline-offset-2 hover:underline"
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
          </dl>
          <pre className="pt-3 font-sans leading-relaxed whitespace-pre-wrap">
            <GitGraphIssueText text={item.message.trim()} linking={issueLinking} />
          </pre>
        </div>
        <div className="max-h-80 min-w-0 overflow-auto border-border/60 py-2 pr-2 pl-1 not-@lg/graph:border-t @lg/graph:border-l @lg/graph:pr-9">
          {files.status === "loading" ? (
            <Spinner className="m-2" size="md" tone="muted" />
          ) : files.status === "error" ? (
            <p className="px-2 py-1 wrap-anywhere text-destructive-foreground">{files.error}</p>
          ) : tree ? (
            <>
              <TreeLevel
                node={tree}
                depth={0}
                onOpenFile={(entry) => onOpenFile(files.entries, files.entries.indexOf(entry))}
              />
              {files.entries.length > 1 ? (
                <Button
                  variant="outline"
                  size="xs"
                  className="mt-2 ml-2"
                  onClick={() => onOpenFile(files.entries, 0)}
                >
                  {gt`Open all changes together`}
                </Button>
              ) : null}
            </>
          ) : null}
        </div>
      </div>
      <Button
        variant="ghost-muted"
        size="icon-xs"
        aria-label={gt`Close commit details`}
        className="absolute top-2 right-2"
        onClick={onClose}
      >
        <X />
      </Button>
    </div>
  );
}
