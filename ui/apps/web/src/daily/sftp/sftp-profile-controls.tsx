import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT } from "gt-react";
import { Download, MoreHorizontal, Pencil, Plus, ServerCog, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { toast } from "../toast";
import { Button } from "../ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "../ui/menus";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/overlays";
import { sftpErrorText } from "./sftp-actions";
import { SftpConnectionDialog } from "./sftp-connection-dialog";
import {
  canImportFromApp,
  importAllSftpFromVsCode,
  importSftpFromApp,
  importSftpFromVsCode,
} from "./sftp-import";
import { callSftp, useSftpStore, type SftpWorkspace } from "./sftp-store";
import type {
  SftpConfigState,
  SftpConnectionProfile,
  SftpWorkspaceConnections,
} from "./sftp-types";

interface Confirmation {
  title: string;
  description: string;
  action: string;
  destructive: boolean;
  run: () => Promise<void>;
}

function ConfirmDialog({
  confirmation,
  onClose,
}: {
  confirmation: Confirmation | null;
  onClose: () => void;
}) {
  const gt = useGT();
  return (
    <Dialog open={confirmation !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-sm" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="text-base">{confirmation?.title}</DialogTitle>
          <DialogDescription>{confirmation?.description}</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {gt`Cancel`}
          </Button>
          <Button
            type="button"
            size="sm"
            variant={confirmation?.destructive ? "destructive" : "default"}
            onClick={() => {
              onClose();
              void confirmation?.run();
            }}
          >
            {confirmation?.action}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function useCanImportFromApp(environmentId: EnvironmentId): boolean {
  const [available, setAvailable] = useState(false);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- asks the server what its computer has to import
  useEffect(() => {
    let current = true;
    canImportFromApp(environmentId).then(
      (found) => current && setAvailable(found),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [environmentId]);
  return available;
}

/** Panel shown when a project has no SFTP connection yet. */
export function SftpEmptyState({
  workspace,
  hasVsCodeConfig,
}: {
  workspace: SftpWorkspace;
  hasVsCodeConfig: boolean;
}) {
  const gt = useGT();
  const [adding, setAdding] = useState(false);
  const [importing, setImporting] = useState(false);
  const canImport = useCanImportFromApp(workspace.environmentId);
  const importButton = (label: string, run: (workspace: SftpWorkspace) => Promise<void>) => (
    <Button
      type="button"
      size="xs"
      variant="outline"
      className="gap-1"
      disabled={importing}
      onClick={() => {
        setImporting(true);
        void run(workspace).finally(() => setImporting(false));
      }}
    >
      <Download className="size-3" />
      {label}
    </Button>
  );
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 px-4 text-center text-muted-foreground">
      <ServerCog className="size-8 opacity-50" />
      <p className="text-xs">
        {gt`Connect this workspace to a server folder to browse, upload, download and diff files over SFTP.`}
      </p>
      <div className="flex flex-wrap justify-center gap-2">
        <Button type="button" size="xs" className="gap-1" onClick={() => setAdding(true)}>
          <Plus className="size-3" />
          {gt`Add connection`}
        </Button>
        {hasVsCodeConfig && importButton(gt`Import from VS Code`, importSftpFromVsCode)}
        {canImport && importButton(gt`Import from another app on this computer`, importSftpFromApp)}
      </div>
      <SftpConnectionDialog
        open={adding}
        onClose={() => setAdding(false)}
        workspace={workspace}
        profile={null}
        profileNames={[]}
      />
    </div>
  );
}

/** Add / Edit / Delete profile and the imports, for a project that has a connection. */
export function SftpProfileMenu({
  workspace,
  connections,
  hasVsCodeConfig,
}: {
  workspace: SftpWorkspace;
  connections: SftpWorkspaceConnections;
  hasVsCodeConfig: boolean;
}) {
  const gt = useGT();
  const [editing, setEditing] = useState<{ profile: SftpConnectionProfile | null } | null>(null);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const canImport = useCanImportFromApp(workspace.environmentId);
  const active =
    connections.profiles.find((profile) => profile.name === connections.activeProfile) ??
    connections.profiles[0]!;
  const { name } = active;

  const deleteActive = async () => {
    try {
      const state = await callSftp<SftpConfigState>(workspace, "deleteProfile", { profile: name });
      useSftpStore.getState().apply(workspace, state);
    } catch (error) {
      toast.error(gt`Could not delete the profile`, { description: sftpErrorText(error) });
    }
  };

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            className="text-muted-foreground hover:text-foreground"
            aria-label={gt`Manage profiles`}
          >
            <MoreHorizontal className="size-3" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem onSelect={() => setEditing({ profile: null })}>
            <Plus />
            {gt`Add profile`}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setEditing({ profile: active })}>
            <Pencil />
            {gt`Edit profile "${{ name }}"`}
          </DropdownMenuItem>
          <DropdownMenuItem
            variant="destructive"
            onSelect={() =>
              setConfirmation({
                title: gt`Delete profile "${{ name }}"?`,
                description: gt`Only the Zerux profile is removed; files and the SSH host stay.`,
                action: gt({ context: "verb, deletes an SFTP profile" })`Delete`,
                destructive: true,
                run: deleteActive,
              })
            }
          >
            <Trash2 />
            {gt`Delete profile`}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {hasVsCodeConfig && (
            <DropdownMenuItem
              onSelect={() =>
                setConfirmation({
                  title: gt`Import again from VS Code?`,
                  description: gt`This replaces all of this workspace's SFTP profiles with the ones in .vscode/sftp.json.`,
                  action: gt`Import from VS Code`,
                  destructive: false,
                  run: () => importSftpFromVsCode(workspace),
                })
              }
            >
              <Download />
              {gt`Import from VS Code`}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onSelect={() => void importAllSftpFromVsCode(workspace)}>
            <Download />
            {gt`Import all projects from VS Code`}
          </DropdownMenuItem>
          {canImport && (
            <DropdownMenuItem onSelect={() => void importSftpFromApp(workspace)}>
              <Download />
              {gt`Import from another app on this computer`}
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      <SftpConnectionDialog
        open={editing !== null}
        onClose={() => setEditing(null)}
        workspace={workspace}
        profile={editing?.profile ?? null}
        profileNames={connections.profiles.map((profile) => profile.name)}
      />
      <ConfirmDialog confirmation={confirmation} onClose={() => setConfirmation(null)} />
    </>
  );
}
