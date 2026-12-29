import { useGT } from "gt-react";
import { ChevronRight, CloudDownload, CloudUpload, GitCompareArrows } from "lucide-react";
import { Fragment, useEffect, useEffectEvent, useState, type ReactNode } from "react";

import { PierreEntryIcon } from "~/components/chat/PierreEntryIcon";
import { joinHostPath } from "~/components/files/filePath";
import { useTheme } from "~/hooks/useTheme";
import { cn } from "~/lib/utils";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "../context-menu";
import { Spinner } from "~/components/ui/spinner";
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
        <div className="flex h-7 items-center gap-1.5 text-xs text-muted-foreground" style={indent}>
          <Spinner size="sm" tone="muted" aria-hidden />
          {gt`Loading…`}
        </div>
      );
    }
    if (listing.status === "error") {
      // The root error is shown once by the panel header.
      return depth === 0 ? null : (
        <div
          className="truncate pe-2 text-xs leading-7 text-destructive-foreground"
          style={indent}
          title={listing.message}
        >
          {listing.message}
        </div>
      );
    }
    if (listing.entries.length === 0) {
      return (
        <div className="text-xs leading-7 text-muted-foreground" style={indent}>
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
      return (
        <Fragment key={entry.path}>
          <ContextMenu>
            <ContextMenuTrigger
              render={
                <button
                  type="button"
                  className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md pe-2 text-left text-sm outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring data-popup-open:bg-accent"
                  style={indent}
                  title={entry.path}
                  {...(entry.isDirectory ? { "aria-expanded": isExpanded } : {})}
                  onClick={() =>
                    entry.isDirectory ? toggle(entry) : void openSftpCompare(workspace, localPath)
                  }
                />
              }
            >
              {entry.isDirectory ? (
                <ChevronRight
                  className={cn(
                    "size-4 shrink-0 text-muted-foreground transition-transform",
                    isExpanded && "rotate-90",
                  )}
                />
              ) : (
                <PierreEntryIcon pathValue={entry.name} kind="file" theme={resolvedTheme} />
              )}
              <span className="min-w-0 truncate">{entry.name}</span>
            </ContextMenuTrigger>
            <ContextMenuContent className="w-52">
              <ContextMenuItem onClick={() => void sftpDownloadRemote(workspace, entry.path)}>
                <CloudDownload />
                {gt({ context: "verb, saves a file" })`Download`}
              </ContextMenuItem>
              {!entry.isDirectory && (
                <>
                  <ContextMenuItem onClick={() => void openSftpCompare(workspace, localPath)}>
                    <GitCompareArrows />
                    {gt`Diff with local`}
                  </ContextMenuItem>
                  <ContextMenuItem onClick={() => void sftpUpload(workspace, localPath)}>
                    <CloudUpload />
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

  return <div className="p-1.5">{renderDirectory(remoteRoot, 0)}</div>;
}
