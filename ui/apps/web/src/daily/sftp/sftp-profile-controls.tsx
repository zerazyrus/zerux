import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT } from "gt-react";
import { Download, MoreHorizontal, Pencil, Plus, ServerCog, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { toast } from "../toast";
import { Button } from "~/components/ui/button";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "~/components/ui/empty";
import { Menu, MenuPopup, MenuItem, MenuSeparator, MenuTrigger } from "~/components/ui/menu";
import {
  Dialog,
  DialogPopup,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "~/components/ui/dialog";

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
      <DialogPopup className="max-w-md">
        <DialogHeader>
          <DialogTitle>{confirmation?.title}</DialogTitle>
          <DialogDescription>{confirmation?.description}</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {gt`Cancel`}
          </Button>
          <Button
            type="button"
            variant={confirmation?.destructive ? "destructive" : "default"}
            onClick={() => {
              onClose();
              void confirmation?.run();
            }}
          >
            {confirmation?.action}
          </Button>
        </DialogFooter>
      </DialogPopup>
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
      size="sm"
      variant="outline"
      disabled={importing}
      onClick={() => {
        setImporting(true);
        void run(workspace).finally(() => setImporting(false));
      }}
    >
      <Download />
      {label}
    </Button>
  );
  return (
    <div className="flex h-full min-h-0 flex-col overflow-y-auto">
      <Empty size="compact">
        <EmptyMedia variant="icon">
          <ServerCog />
        </EmptyMedia>
        <EmptyHeader>
          <EmptyTitle>SFTP</EmptyTitle>
          <EmptyDescription>
            {gt`Connect this workspace to a server folder to browse, upload, download and diff files over SFTP.`}
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent className="flex-row flex-wrap justify-center gap-2">
          <Button type="button" size="sm" onClick={() => setAdding(true)}>
            <Plus />
            {gt`Add connection`}
          </Button>
          {hasVsCodeConfig && importButton(gt`Import from VS Code`, importSftpFromVsCode)}
          {canImport &&
            importButton(gt`Import from another app on this computer`, importSftpFromApp)}
        </EmptyContent>
      </Empty>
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
      <Menu>
        <MenuTrigger
          render={
            <Button
              type="button"
              variant="ghost-muted"
              size="icon-xs"
              aria-label={gt`Manage profiles`}
            />
          }
        >
          <MoreHorizontal />
        </MenuTrigger>
        <MenuPopup align="end">
          <MenuItem onClick={() => setEditing({ profile: null })}>
            <Plus />
            {gt`Add profile`}
          </MenuItem>
          <MenuItem onClick={() => setEditing({ profile: active })}>
            <Pencil />
            {gt`Edit profile "${{ name }}"`}
          </MenuItem>
          <MenuItem
            variant="destructive"
            onClick={() =>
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
          </MenuItem>
          <MenuSeparator />
          {hasVsCodeConfig && (
            <MenuItem
              onClick={() =>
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
            </MenuItem>
          )}
          <MenuItem onClick={() => void importAllSftpFromVsCode(workspace)}>
            <Download />
            {gt`Import all projects from VS Code`}
          </MenuItem>
          {canImport && (
            <MenuItem onClick={() => void importSftpFromApp(workspace)}>
              <Download />
              {gt`Import from another app on this computer`}
            </MenuItem>
          )}
        </MenuPopup>
      </Menu>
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
