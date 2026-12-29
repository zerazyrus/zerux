import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT } from "gt-react";
import { FileKey } from "lucide-react";
import { useState } from "react";

import { callDaily, failureText } from "../call";
import { Button } from "../ui/button";
import { Input, Label } from "../ui/field";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/overlays";
import type { SshTarget, SshTargetInput } from "./sftp-types";
import { defaultSshLabel, EMPTY_SSH_HOST, spreadSshHost, sshHostPort } from "./ssh-host-input";

export const addSshTarget = (environmentId: EnvironmentId, target: SshTargetInput) =>
  callDaily<SshTarget>(environmentId, "sftp", "addTarget", { target });

interface SftpHostDialogProps {
  environmentId: EnvironmentId;
  onAdded: (target: SshTarget) => void;
  onClose: () => void;
}

function HostForm({ environmentId, onAdded, onClose }: SftpHostDialogProps) {
  const gt = useGT();
  const [draft, setDraft] = useState(EMPTY_SSH_HOST);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const update = (patch: Partial<typeof draft>) =>
    setDraft((current) => ({ ...current, ...patch }));

  const submit = async () => {
    const filled = spreadSshHost(draft);
    const { host, username } = filled;
    const port = sshHostPort(filled);
    if (!host) return setError(gt`Host or SSH config alias is required`);
    if (port === null) return setError(gt`Port must be between 1 and 65535`);
    const identityFile = draft.identityFile.trim();
    setSaving(true);
    try {
      const target = await addSshTarget(environmentId, {
        label: draft.label.trim() || defaultSshLabel(host, port, username),
        configHost: host,
        host,
        port,
        username,
        ...(identityFile ? { identityFile } : {}),
        source: "manual",
      });
      onAdded(target);
      onClose();
    } catch (saveError) {
      setError(failureText(saveError));
      setSaving(false);
    }
  };

  return (
    <form
      noValidate
      className="flex min-h-0 flex-1 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (!saving) void submit();
      }}
    >
      <DialogHeader className="shrink-0 gap-1.5 border-b border-border/60 px-6 pt-6 pr-12 pb-4 text-left">
        <DialogTitle>{gt`Add SSH host`}</DialogTitle>
        <DialogDescription>
          {gt`Add a persistent machine you can log into over SSH.`}
        </DialogDescription>
      </DialogHeader>
      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
        <div className="grid grid-cols-2 gap-3">
          <div className="space-y-1.5">
            <Label htmlFor="ssh-target-label">
              {gt({ context: "noun, the name shown for an SSH host" })`Label`}
            </Label>
            <Input
              id="ssh-target-label"
              value={draft.label}
              placeholder={gt`My server`}
              onChange={(event) => update({ label: event.target.value })}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="ssh-target-host">{gt`Host or alias *`}</Label>
            <Input
              id="ssh-target-host"
              value={draft.host}
              autoFocus
              placeholder={gt`server, deploy@server:2222, ssh://server`}
              onChange={(event) => update({ host: event.target.value })}
              onBlur={() => setDraft(spreadSshHost)}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="ssh-target-username">{gt`Username`}</Label>
            <Input
              id="ssh-target-username"
              value={draft.username}
              placeholder="deploy"
              onChange={(event) => update({ username: event.target.value })}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="ssh-target-port">
              {gt({ context: "noun, the port an SSH server listens on" })`Port`}
            </Label>
            <Input
              id="ssh-target-port"
              type="number"
              min={1}
              max={65535}
              value={draft.port}
              placeholder="22"
              onChange={(event) => update({ port: event.target.value })}
            />
          </div>
          <div className="col-span-2 space-y-1.5">
            <Label htmlFor="ssh-target-identity" className="flex items-center gap-1.5">
              <FileKey className="size-3.5" />
              {gt`Identity file`}
            </Label>
            <Input
              id="ssh-target-identity"
              value={draft.identityFile}
              placeholder={gt`~/.ssh/id_ed25519 (leave empty for SSH agent)`}
              onChange={(event) => update({ identityFile: event.target.value })}
            />
            <p className="text-[11px] text-muted-foreground">
              {gt`Optional. SSH agent is used by default.`}
            </p>
          </div>
          {error && <p className="col-span-2 text-xs break-words text-destructive">{error}</p>}
        </div>
      </div>
      <DialogFooter className="shrink-0 gap-2 border-t border-border/60 bg-muted/10 px-6 py-4 sm:justify-end">
        <Button type="button" variant="outline" size="sm" onClick={onClose}>
          {gt`Cancel`}
        </Button>
        <Button type="submit" size="sm" disabled={saving}>
          {gt`Add host`}
        </Button>
      </DialogFooter>
    </form>
  );
}

/** Saves an SSH host that SFTP profiles can use. */
export function SftpHostDialog({ open, ...props }: SftpHostDialogProps & { open: boolean }) {
  return (
    <Dialog open={open} onOpenChange={(next) => !next && props.onClose()}>
      <DialogContent className="flex max-h-[calc(100vh-3rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-xl">
        <HostForm {...props} />
      </DialogContent>
    </Dialog>
  );
}
