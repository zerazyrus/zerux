import { useGT } from "gt-react";
import { Minus, Plus } from "lucide-react";
import { useRef, useState } from "react";

import { useFileContextMenu } from "~/fileContextMenu";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import { useRightPanelStore } from "~/rightPanelStore";
import { callDaily, failureText } from "../call";
import { CompareDialog, type CompareTarget, type CompareVersions } from "../compare";
import type { DailyPanelProps } from "../panel";
import { toast } from "../toast";
import { Button } from "~/components/ui/button";
import { Spinner } from "~/components/ui/spinner";
import { BulkActionBar } from "./BulkActionBar";
import {
  changeSections,
  entryKey,
  indexPaths,
  treeRows,
  type ChangeArea,
  type ChangeEntry,
  type ChangeRow,
  type ChangesStatus,
} from "./change-entries";
import { EntryRow, FolderRow, SectionActions, SectionHeader } from "./ChangeRows";
import type { ChangeActions } from "./ChangeRows";
import type { ActionKind } from "./commit-actions";
import { CommitArea, type CommandFailure } from "./CommitArea";
import { useCommitDrafts } from "./commit-drafts";
import { DiscardDialog, type PendingDiscard } from "./DiscardDialog";
import { HeadRow } from "./HeadRow";
import { ListHeader, type ChangesView } from "./ListHeader";
import { useChangesStatus } from "./use-changes-status";
import { useSelection } from "./use-selection";

const VIEW_KEY = "zerux:changes-view";
/** Rows a section draws before asking; an unignored build folder can hold tens of thousands. */
const ROW_LIMIT = 300;
/** A command line holds only so many names. */
const FILES_PER_COMMAND = 500;

const NO_ENTRIES: readonly ChangeEntry[] = [];

/** The entry's path as the file panel wants it: from the thread's folder, else from the disk's root. */
function panelPath(root: string, cwd: string, path: string): string {
  const folder = cwd.replaceAll("\\", "/").replace(/\/$/, "");
  if (!folder.startsWith(`${root}/`)) return path;
  const prefix = `${folder.slice(root.length + 1)}/`;
  return path.startsWith(prefix) ? path.slice(prefix.length) : `${root}/${path}`;
}

function toggled(set: ReadonlySet<string>, key: string): ReadonlySet<string> {
  const next = new Set(set);
  if (!next.delete(key)) next.add(key);
  return next;
}

export function ChangesPanel({
  environmentId,
  threadRef,
  projectId,
  cwd,
  visible,
}: DailyPanelProps) {
  const gt = useGT();
  const { status, error, refresh } = useChangesStatus(environmentId, cwd, visible);
  const checkoutKey = `${environmentId}:${cwd}`;
  const message = useCommitDrafts((drafts) => drafts.byCheckout[checkoutKey] ?? "");
  const writeDraft = (text: string) => useCommitDrafts.getState().write(checkoutKey, text);

  const [running, setRunning] = useState<ActionKind | null>(null);
  const [moving, setMoving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [failure, setFailure] = useState<CommandFailure | null>(null);
  const [generating, setGenerating] = useState(false);
  const generation = useRef(0);
  const [pendingDiscard, setPendingDiscard] = useState<PendingDiscard | null>(null);
  const [openKey, setOpenKey] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [uncut, setUncut] = useState<ReadonlySet<string>>(() => new Set());
  const [filter, setFilter] = useState("");
  const [filtering, setFiltering] = useState(false);
  const [view, setView] = useState<ChangesView>(() =>
    localStorage.getItem(VIEW_KEY) === "tree" ? "tree" : "list",
  );
  const rootRef = useRef<HTMLDivElement>(null);
  const fileMenu = useFileContextMenu(environmentId);

  const entries = status?.entries ?? NO_ENTRIES;
  const filtered = filter.trim() !== "";
  const sections = changeSections(entries, filter).map((section) => {
    const isCollapsed = collapsed.has(section.area);
    const all: ChangeRow[] = isCollapsed
      ? []
      : view === "tree"
        ? treeRows(section, collapsed)
        : section.entries.map((entry) => ({ type: "file", entry, depth: 0 }));
    const rows = uncut.has(section.area) ? all : all.slice(0, ROW_LIMIT);
    return { ...section, isCollapsed, rows, hidden: all.length - rows.length };
  });

  const selection = useSelection({
    entries: sections.flatMap(({ rows }) =>
      rows.flatMap((row) => (row.type === "file" ? [row.entry] : [])),
    ),
    containerRef: rootRef,
    onOpen: (entry) => setOpenKey(entryKey(entry)),
  });
  const stageable = selection.selected.filter((entry) => entry.area !== "staged");
  const unstageable = selection.selected.filter((entry) => entry.area === "staged");

  const openEntry = openKey ? entries.find((entry) => entryKey(entry) === openKey) : undefined;
  // The change was staged, committed or undone meanwhile; its return must not reopen the dialog.
  if (openKey !== null && !openEntry) setOpenKey(null);

  const call = <Result,>(action: string, request: Record<string, unknown> = {}) =>
    callDaily<Result>(environmentId, "changes", action, { path: cwd, ...request });

  const callForFiles = async (
    action: "stage" | "unstage" | "discard",
    files: readonly string[],
  ) => {
    for (let at = 0; at < files.length; at += FILES_PER_COMMAND) {
      await call(action, { files: files.slice(at, at + FILES_PER_COMMAND) });
    }
  };

  // Git locks the index, so two commands at once would fail; each waits for the one before it.
  const lastCommand = useRef<Promise<unknown>>(Promise.resolve());
  const inTurn = <Result,>(work: () => Promise<Result>): Promise<Result> => {
    const turn = lastCommand.current.then(work);
    lastCommand.current = turn.catch(() => undefined);
    return turn;
  };

  const move = async (work: () => Promise<void>, failed: string) => {
    setMoving(true);
    try {
      await inTurn(work);
    } catch (cause) {
      toast.error(failed, { description: failureText(cause) });
    }
    await refresh();
    setMoving(false);
  };

  const stage = (list: readonly ChangeEntry[]) =>
    void move(() => callForFiles("stage", indexPaths(list)), gt`Could not stage`);
  const unstage = (list: readonly ChangeEntry[]) =>
    void move(() => callForFiles("unstage", indexPaths(list)), gt`Could not unstage`);

  const discard = async ({ entries: list }: PendingDiscard) => {
    if (list[0]?.area !== "staged") {
      await callForFiles(
        "discard",
        list.map((entry) => entry.path),
      );
      return;
    }
    // Read again: a file edited while the question was open must keep those edits.
    const now = await call<ChangesStatus>("status");
    const edited = new Set(
      now.entries.filter(({ area }) => area !== "staged").map(({ path }) => path),
    );
    const files = indexPaths(list);
    await callForFiles("unstage", files);
    await callForFiles(
      "discard",
      files.filter((path) => !edited.has(path)),
    );
  };

  const confirmDiscard = () => {
    if (!pendingDiscard) return;
    setPendingDiscard(null);
    selection.clear();
    void move(() => discard(pendingDiscard), gt`Could not discard`);
  };

  const failureTitle = (kind: ActionKind): string => {
    switch (kind) {
      case "stage":
        return gt`Could not stage`;
      case "fetch":
        return gt`Fetch failed`;
      case "pull":
        return gt`Pull failed`;
      case "push":
        return gt`Push failed`;
      case "sync":
        return gt`Sync failed`;
      case "publish":
        return gt`Publish failed`;
      default:
        return gt`Commit failed`;
    }
  };

  const run = async (kind: ActionKind) => {
    setRunning(kind);
    setFailure(null);
    let step = kind;
    const commit = async (options: { amend?: boolean; all?: boolean } = {}) => {
      await call("commit", { message, ...options });
      writeDraft("");
    };
    try {
      await inTurn(async () => {
        switch (kind) {
          case "commit":
            return commit();
          case "commit_all":
            return commit({ all: true });
          case "amend":
            return commit({ amend: true });
          case "commit_push":
          case "commit_sync":
            await commit();
            step = kind === "commit_push" ? "push" : "sync";
            await call(step);
            return;
          case "publish":
            await call("push");
            return;
          default:
            await call(kind);
        }
      });
    } catch (cause) {
      setFailure({ title: failureTitle(step), output: failureText(cause) });
    }
    await refresh();
    setRunning(null);
  };

  const generate = async () => {
    const id = ++generation.current;
    setGenerating(true);
    setFailure(null);
    try {
      const answer = await call<{ message: string }>("message", projectId ? { projectId } : {});
      const draft = useCommitDrafts.getState().byCheckout[checkoutKey] ?? "";
      if (generation.current === id && draft.trim() === "") writeDraft(answer.message);
    } catch (cause) {
      if (generation.current === id) {
        setFailure({ title: gt`Could not write a message`, output: failureText(cause) });
      }
    }
    if (generation.current === id) setGenerating(false);
  };

  const stopGenerating = () => {
    generation.current += 1;
    setGenerating(false);
  };

  const copyPath = async (text: string) => {
    try {
      await writeTextToClipboard(text);
      toast.success(gt`Path copied`);
    } catch (cause) {
      toast.error(gt`Could not copy`, { description: failureText(cause) });
    }
  };

  const root = status?.root ?? cwd;
  const { revealLabel } = fileMenu.capabilities;
  const actions: ChangeActions = {
    stage,
    unstage,
    discard: (list, many) => setPendingDiscard({ entries: list, many }),
    openFile: (entry) =>
      useRightPanelStore.getState().openFile(threadRef, panelPath(root, cwd, entry.path)),
    copyPath: (entry, form) =>
      void copyPath(form === "absolute" ? `${root}/${entry.path}` : entry.path),
    reveal:
      revealLabel === undefined
        ? null
        : {
            label: revealLabel,
            run: (entry) =>
              void fileMenu.activate("reveal-in-folder", {
                environmentId,
                filePath: entry.path,
                workspaceRoot: root,
              }),
          },
  };

  const sectionLabels: Record<ChangeArea, string> = {
    conflicted: gt`Merge conflicts`,
    staged: gt`Staged changes`,
    unstaged: gt`Changes`,
    untracked: gt({ context: "files git does not track yet" })`Untracked`,
  };

  const compareTarget = (entry: ChangeEntry): CompareTarget => {
    const staged = entry.area === "staged";
    return {
      path: entry.path,
      sides: staged
        ? gt`HEAD ↔ Staged`
        : entry.area === "conflicted"
          ? gt`Current branch ↔ Working tree`
          : gt`Staged ↔ Working tree`,
      key: [entryKey(entry), status?.head, entry.status, entry.added, entry.removed].join(":"),
      load: () =>
        call<CompareVersions>("versions", {
          file: entry.path,
          staged,
          ...(entry.oldPath ? { oldFile: entry.oldPath } : {}),
        }),
      actions: (
        <Button
          variant="outline"
          size="xs"
          disabled={moving || running !== null}
          onClick={() => {
            setOpenKey(null);
            (staged ? unstage : stage)([entry]);
          }}
        >
          {staged ? <Minus /> : <Plus />}
          {staged
            ? gt({ context: "git, verb" })`Unstage`
            : entry.area === "conflicted"
              ? gt`Mark as resolved`
              : gt({ context: "git, verb" })`Stage`}
        </Button>
      ),
    };
  };

  const refreshNow = async () => {
    setRefreshing(true);
    await refresh();
    setRefreshing(false);
  };

  if (!status) {
    return error === null ? (
      <div className="flex h-full items-center justify-center">
        <Spinner size="md" tone="muted" />
      </div>
    ) : (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
        <p className="text-sm wrap-anywhere text-muted-foreground">{error}</p>
        <Button variant="outline" size="sm" onClick={() => void refresh()}>
          {gt`Try again`}
        </Button>
      </div>
    );
  }

  return (
    <div ref={rootRef} className="relative flex h-full flex-col overflow-hidden bg-background">
      <HeadRow
        status={status}
        busy={moving || running !== null}
        onContinue={() => void move(() => call("continue"), gt`Could not continue`)}
        onAbort={() => void move(() => call("abort"), gt`Could not abort`)}
      />
      <div className="relative flex min-h-0 flex-1 flex-col overflow-auto pb-2">
        <CommitArea
          message={message}
          context={{ status, hasMessage: message.trim() !== "", running }}
          generating={generating}
          failure={failure}
          onMessageChange={writeDraft}
          onGenerate={() => void generate()}
          onStopGenerating={stopGenerating}
          onRun={(kind) => void run(kind)}
          onDismissFailure={() => setFailure(null)}
        />
        <ListHeader
          threadRef={threadRef}
          count={entries.length}
          filter={filter}
          onFilterChange={setFilter}
          filtering={filtering}
          onFilteringChange={setFiltering}
          view={view}
          onViewChange={(next) => {
            localStorage.setItem(VIEW_KEY, next);
            setView(next);
          }}
          refreshing={refreshing}
          onRefresh={() => void refreshNow()}
        />
        {error !== null ? (
          <p className="px-3 pb-2 text-xs wrap-anywhere text-destructive-foreground">{error}</p>
        ) : null}
        {sections.map((section) => (
          <div key={section.area} className="pb-2">
            <SectionHeader
              label={sectionLabels[section.area]}
              count={section.entries.length}
              isCollapsed={section.isCollapsed}
              onToggle={() => setCollapsed((previous) => toggled(previous, section.area))}
              actions={
                // Filtered rows are only some of the section, which "all" would misstate.
                filtered ? null : (
                  <SectionActions
                    area={section.area}
                    entries={section.entries}
                    disabled={moving || running !== null}
                    actions={actions}
                  />
                )
              }
            />
            {section.rows.map((row) =>
              row.type === "folder" ? (
                <FolderRow
                  key={row.key}
                  name={row.name}
                  area={section.area}
                  depth={row.depth}
                  entries={row.entries}
                  isCollapsed={collapsed.has(row.key)}
                  onToggle={() => setCollapsed((previous) => toggled(previous, row.key))}
                  hideActions={filtered}
                  disabled={moving || running !== null}
                  actions={actions}
                />
              ) : (
                <EntryRow
                  key={entryKey(row.entry)}
                  entry={row.entry}
                  depth={row.depth}
                  showFolder={view === "list"}
                  selected={selection.isSelected(entryKey(row.entry))}
                  open={openKey === entryKey(row.entry)}
                  onClick={(event) => selection.click(event, row.entry)}
                  onView={() => setOpenKey(entryKey(row.entry))}
                  onRightClick={() => selection.rightClick(row.entry)}
                  actions={actions}
                />
              ),
            )}
            {section.hidden > 0 ? (
              <div className="flex justify-center py-1">
                <Button
                  variant="ghost-muted"
                  size="xs"
                  onClick={() => setUncut((previous) => toggled(previous, section.area))}
                >
                  {gt`Show ${{ count: section.hidden }} more`}
                </Button>
              </div>
            ) : null}
          </div>
        ))}
        {sections.length === 0 ? (
          <p className="px-3 py-8 text-center text-sm text-muted-foreground">
            {entries.length > 0 ? gt`No files match the filter.` : gt`No uncommitted changes.`}
          </p>
        ) : null}
      </div>
      {selection.selected.length > 0 ? (
        <BulkActionBar
          selectedCount={selection.selected.length}
          stageableCount={stageable.length}
          unstageableCount={unstageable.length}
          busy={moving || running !== null}
          onStage={() => {
            selection.clear();
            stage(stageable);
          }}
          onUnstage={() => {
            selection.clear();
            unstage(unstageable);
          }}
          onClear={selection.clear}
        />
      ) : null}
      <DiscardDialog
        pending={pendingDiscard}
        onCancel={() => setPendingDiscard(null)}
        onConfirm={confirmDiscard}
      />
      <CompareDialog
        target={openEntry ? compareTarget(openEntry) : null}
        onClose={() => setOpenKey(null)}
      />
    </div>
  );
}
