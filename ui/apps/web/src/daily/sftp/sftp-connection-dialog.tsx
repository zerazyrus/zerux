import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT } from "gt-react";
import { Plus } from "lucide-react";
import { useEffect, useState } from "react";

import { callDaily } from "../call";
import { Button } from "../ui/button";
import { Switch } from "../ui/controls";
import { Input, Label, Textarea } from "../ui/field";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "../ui/overlays";
import { sftpErrorText } from "./sftp-actions";
import { addSshTarget, SftpHostDialog } from "./sftp-host-dialog";
import { pickedSshAlias, SftpHostPicker } from "./sftp-host-picker";
import { callSftp, useSftpStore, type SftpWorkspace } from "./sftp-store";
import {
  DEFAULT_SFTP_IGNORE,
  DEFAULT_SFTP_TERMINAL_COMMAND,
  type SftpConfigState,
  type SftpConnectionProfile,
  type SshAliasRoute,
  type SshTarget,
} from "./sftp-types";

const initialForm = (profile: SftpConnectionProfile | null) => ({
  name: profile?.name ?? "",
  sshTargetId: profile?.sshTargetId ?? "",
  remotePath: profile?.remotePath ?? "",
  uploadOnSave: profile?.uploadOnSave ?? false,
  ignore: (profile?.ignore ?? DEFAULT_SFTP_IGNORE).join("\n"),
  terminalCommand: profile?.terminalCommand ?? "",
  sudo: profile?.sudo ?? false,
});

function useSshHosts(environmentId: EnvironmentId) {
  const [targets, setTargets] = useState<readonly SshTarget[]>([]);
  const [aliases, setAliases] = useState<readonly string[]>([]);
  const [error, setError] = useState<string | null>(null);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the hosts from the server each time the form opens
  useEffect(() => {
    let current = true;
    const read = <Result,>(action: string, keep: (result: Result) => void) =>
      callDaily<Result>(environmentId, "sftp", action, {}).then(
        (result) => current && keep(result),
        (failure: unknown) => current && setError(sftpErrorText(failure)),
      );
    void read("listTargets", setTargets);
    void read("sshAliases", setAliases);
    return () => {
      current = false;
    };
  }, [environmentId]);
  return {
    targets,
    aliases,
    error,
    add: (target: SshTarget) => setTargets((known) => [...known, target]),
  };
}

function ConnectionForm({
  workspace,
  profile: initialProfile,
  profileNames,
  onClose,
}: {
  workspace: SftpWorkspace;
  profile: SftpConnectionProfile | null;
  profileNames: readonly string[];
  onClose: () => void;
}) {
  const gt = useGT();
  // The caller forgets the profile while the dialog still fades out.
  const [profile] = useState(initialProfile);
  const [form, setForm] = useState(() => initialForm(profile));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [addingHost, setAddingHost] = useState(false);
  const { environmentId } = workspace;
  const hosts = useSshHosts(environmentId);
  const update = (patch: Partial<typeof form>) => setForm((current) => ({ ...current, ...patch }));

  const problem = (): string | null => {
    const name = form.name.trim();
    if (!name) return gt`Enter a profile name.`;
    if (name !== profile?.name && profileNames.includes(name)) {
      return gt`Another profile already uses this name.`;
    }
    if (!form.sshTargetId) return gt`Choose an SSH host.`;
    if (!form.remotePath.trim().startsWith("/")) {
      return gt`Remote path must be absolute, e.g. /var/www/site.`;
    }
    return null;
  };

  /** The chosen host's id; an alias of ~/.ssh/config is saved as a host first. */
  const savedTargetId = async (): Promise<string> => {
    const alias = pickedSshAlias(form.sshTargetId);
    if (alias === null) return form.sshTargetId;
    const route = await callDaily<SshAliasRoute | null>(environmentId, "sftp", "resolveAlias", {
      alias,
    });
    if (!route) throw new Error(gt`~/.ssh/config no longer has the host ${{ alias }}.`);
    const target = await addSshTarget(environmentId, {
      label: alias,
      configHost: alias,
      ...route,
      source: "ssh-config",
    });
    hosts.add(target);
    // A second try after a failed save must not add the host again.
    update({ sshTargetId: target.id });
    return target.id;
  };

  const submit = async () => {
    const found = problem();
    setError(found);
    if (found) return;
    setSaving(true);
    try {
      const terminalCommand = form.terminalCommand.trim();
      const saved: SftpConnectionProfile = {
        name: form.name.trim(),
        sshTargetId: await savedTargetId(),
        remotePath: form.remotePath.trim(),
        uploadOnSave: form.uploadOnSave,
        ignore: form.ignore.split("\n"),
        ...(terminalCommand ? { terminalCommand } : {}),
        ...(form.sudo ? { sudo: true } : {}),
      };
      const state = await callSftp<SftpConfigState>(workspace, "saveProfile", {
        previousName: profile?.name ?? null,
        profile: saved,
      });
      useSftpStore.getState().apply(workspace, state);
      onClose();
    } catch (saveError) {
      setError(sftpErrorText(saveError));
    }
    setSaving(false);
  };

  const shownError = error ?? hosts.error;
  return (
    <>
      <DialogHeader>
        <DialogTitle className="text-base">
          {profile ? gt`Edit SFTP profile` : gt`Add SFTP connection`}
        </DialogTitle>
      </DialogHeader>
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (!saving) void submit();
        }}
      >
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="sftp-profile-name">{gt`Profile name`}</Label>
          <Input
            id="sftp-profile-name"
            value={form.name}
            placeholder={gt`e.g. dev, prod`}
            autoFocus
            onChange={(event) => update({ name: event.target.value })}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between gap-2">
            <Label htmlFor="sftp-profile-host">{gt`SSH host`}</Label>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              className="gap-1 text-muted-foreground"
              onClick={() => setAddingHost(true)}
            >
              <Plus className="size-3" />
              {gt`Add SSH host`}
            </Button>
          </div>
          <SftpHostPicker
            id="sftp-profile-host"
            value={form.sshTargetId}
            onChange={(sshTargetId) => update({ sshTargetId })}
            targets={hosts.targets}
            aliases={hosts.aliases}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="sftp-profile-remote">{gt`Remote path`}</Label>
          <Input
            id="sftp-profile-remote"
            value={form.remotePath}
            placeholder="/var/www/site"
            onChange={(event) => update({ remotePath: event.target.value })}
          />
        </div>
        <div className="flex items-center justify-between gap-2">
          <Label htmlFor="sftp-profile-upload-on-save">{gt`Upload on save`}</Label>
          <Switch
            id="sftp-profile-upload-on-save"
            checked={form.uploadOnSave}
            onCheckedChange={(uploadOnSave) => update({ uploadOnSave })}
          />
        </div>
        <div className="flex items-center justify-between gap-3">
          <div className="flex min-w-0 flex-col gap-0.5">
            <Label htmlFor="sftp-profile-sudo">{gt`Upload as root (sudo)`}</Label>
            <p className="text-xs text-muted-foreground">
              {gt`For logins like devops that need sudo su; asks for the login password once per session`}
            </p>
          </div>
          <Switch
            id="sftp-profile-sudo"
            checked={form.sudo}
            onCheckedChange={(sudo) => update({ sudo })}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="sftp-profile-ignore">{gt`Ignore (one glob per line)`}</Label>
          <Textarea
            id="sftp-profile-ignore"
            rows={4}
            className="font-mono text-xs"
            value={form.ignore}
            onChange={(event) => update({ ignore: event.target.value })}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="sftp-profile-terminal">{gt`Terminal command (optional)`}</Label>
          <Input
            id="sftp-profile-terminal"
            className="font-mono text-xs"
            value={form.terminalCommand}
            placeholder={DEFAULT_SFTP_TERMINAL_COMMAND}
            onChange={(event) => update({ terminalCommand: event.target.value })}
          />
        </div>
        {shownError && <p className="text-xs break-words text-destructive">{shownError}</p>}
        <DialogFooter>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {gt`Cancel`}
          </Button>
          <Button type="submit" size="sm" disabled={saving}>
            {gt({ context: "verb, saves an SFTP connection" })`Save`}
          </Button>
        </DialogFooter>
      </form>
      {/* Outside the form: submitting this one bubbles through React to its parents. */}
      <SftpHostDialog
        open={addingHost}
        environmentId={environmentId}
        onClose={() => setAddingHost(false)}
        onAdded={(target) => {
          hosts.add(target);
          update({ sshTargetId: target.id });
        }}
      />
    </>
  );
}

/** Add/edit form for one SFTP profile of a project. */
export function SftpConnectionDialog({
  open,
  onClose,
  ...form
}: {
  open: boolean;
  onClose: () => void;
  workspace: SftpWorkspace;
  /** Profile being edited; null adds a new one. */
  profile: SftpConnectionProfile | null;
  profileNames: readonly string[];
}) {
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-md" showCloseButton={false}>
        <ConnectionForm onClose={onClose} {...form} />
      </DialogContent>
    </Dialog>
  );
}
