import { useGT } from "gt-react";
import {
  ChevronRight,
  CloudDownload,
  CloudUpload,
  Folder,
  FolderOpen,
  GitCompareArrows,
  Loader2,
} from "lucide-react";
import { Fragment, useEffect, useEffectEvent, useState, type ReactNode } from "react";

import { PierreEntryIcon } from "~/components/chat/PierreEntryIcon";
import { joinHostPath } from "~/components/files/filePath";
import { useTheme } from "~/hooks/useTheme";
import { cn } from "~/lib/utils";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "../ui/menus";
import { openSftpCompare, sftpDownloadRemote, sftpErrorText, sftpUpload } from "./sftp-actions";
import { callSftp, type SftpWorkspace } from "./sftp-store";
import type { SftpRemoteEntry } from "./sftp-types";

type DirectoryListing =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ready"; entries: SftpRemoteEntry[] };

/** Remote folders load on first expand; folders sort first, as the server listing returns them. */
export function SftpRemoteTree({
  workspace,
  remoteRoot,
  onRootError,
}: {
  workspace: SftpWorkspace;
  remoteRoot: string;
  /** Called when the root listing fails, so the panel can show the connection error. */
  onRootError: (message: string | null) => void;
}) {
  const gt = useGT();
  const { resolvedTheme } = useTheme();
  const [listings, setListings] = useState<Record<string, DirectoryListing>>({});
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());

  const loadDirectory = async (remoteDir: string) => {
    const show = (listing: DirectoryListing) => {
      setListings((current) => ({ ...current, [remoteDir]: listing }));
      if (remoteDir === remoteRoot && listing.status !== "loading") {
        onRootError(listing.status === "error" ? listing.message : null);
      }
    };
    show({ status: "loading" });
    try {
      const entries = await callSftp<SftpRemoteEntry[]>(workspace, "list", {
        remotePath: remoteDir,
      });
      show({ status: "ready", entries });
    } catch (error) {
      show({ status: "error", message: sftpErrorText(error) });
    }
  };
  const loadRoot = useEffectEvent(() => void loadDirectory(remoteRoot));
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- lists the server's folder once; the panel remounts the tree for another profile or a refresh
  useEffect(() => loadRoot(), []);

  const toggle = (entry: SftpRemoteEntry) => {
    const next = new Set(expanded);
    if (!next.delete(entry.path)) {
      next.add(entry.path);
      const listing = listings[entry.path];
      if (!listing || listing.status === "error") void loadDirectory(entry.path);
    }
    setExpanded(next);
  };

  const renderDirectory = (remoteDir: string, depth: number): ReactNode => {
    const listing = listings[remoteDir];
    const indent = { paddingLeft: depth * 16 + 8 };
    if (!listing || listing.status === "loading") {
      return (
        <div className="flex items-center gap-1 py-1 text-xs text-muted-foreground" style={indent}>
          <Loader2 className="size-3 animate-spin" />
          {gt`Loading…`}
        </div>
      );
    }
    if (listing.status === "error") {
      // The root error is shown once by the panel header.
      return depth === 0 ? null : (
        <div
          className="truncate py-1 text-xs text-destructive"
          style={indent}
          title={listing.message}
        >
          {listing.message}
        </div>
      );
    }
    if (listing.entries.length === 0) {
      return (
        <div className="py-1 text-xs text-muted-foreground" style={indent}>
          {gt`Empty folder`}
        </div>
      );
    }
    return listing.entries.map((entry) => {
      const isExpanded = expanded.has(entry.path);
      const localPath = joinHostPath(
        workspace.workspacePath,
        entry.path.slice(remoteRoot.length).replace(/^\/+/, ""),
      );
      const EntryFolder = isExpanded ? FolderOpen : Folder;
      return (
        <Fragment key={entry.path}>
          <ContextMenu>
            <ContextMenuTrigger asChild>
              <button
                type="button"
                className="flex w-full cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-left text-xs hover:bg-accent"
                style={indent}
                title={entry.path}
                {...(entry.isDirectory ? { "aria-expanded": isExpanded } : {})}
                onClick={() =>
                  entry.isDirectory ? toggle(entry) : void openSftpCompare(workspace, localPath)
                }
              >
                {entry.isDirectory ? (
                  <>
                    <ChevronRight
                      className={cn(
                        "size-3 shrink-0 text-muted-foreground transition-transform",
                        isExpanded && "rotate-90",
                      )}
                    />
                    <EntryFolder className="size-3 shrink-0 text-muted-foreground" />
                  </>
                ) : (
                  <>
                    <span className="size-3 shrink-0" />
                    <PierreEntryIcon
                      pathValue={entry.name}
                      kind="file"
                      theme={resolvedTheme}
                      className="size-3"
                    />
                  </>
                )}
                <span className="truncate">{entry.name}</span>
              </button>
            </ContextMenuTrigger>
            <ContextMenuContent className="w-52">
              <ContextMenuItem onSelect={() => void sftpDownloadRemote(workspace, entry.path)}>
                <CloudDownload className="size-3.5" />
                {gt({ context: "verb, saves a file" })`Download`}
              </ContextMenuItem>
              {!entry.isDirectory && (
                <>
                  <ContextMenuItem onSelect={() => void openSftpCompare(workspace, localPath)}>
                    <GitCompareArrows className="size-3.5" />
                    {gt`Diff with local`}
                  </ContextMenuItem>
                  <ContextMenuItem onSelect={() => void sftpUpload(workspace, localPath)}>
                    <CloudUpload className="size-3.5" />
                    {gt`Upload local copy`}
                  </ContextMenuItem>
                </>
              )}
            </ContextMenuContent>
          </ContextMenu>
          {entry.isDirectory && isExpanded && renderDirectory(entry.path, depth + 1)}
        </Fragment>
      );
    });
  };

  return <div className="py-1">{renderDirectory(remoteRoot, 0)}</div>;
}
