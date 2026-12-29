import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useGT } from "gt-react";
import { useState } from "react";

import { callDaily, failureText } from "../call";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Label } from "~/components/ui/label";
import {
  Dialog,
  DialogPopup,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "~/components/ui/dialog";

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
      className="contents"
      onSubmit={(event) => {
        event.preventDefault();
        if (!saving) void submit();
      }}
    >
      <DialogHeader>
        <DialogTitle>{gt`Add SSH host`}</DialogTitle>
        <DialogDescription>
          {gt`Add a persistent machine you can log into over SSH.`}
        </DialogDescription>
      </DialogHeader>
      <DialogPanel>
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="flex min-w-0 flex-col gap-1.5">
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
          <div className="flex min-w-0 flex-col gap-1.5">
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
          <div className="flex min-w-0 flex-col gap-1.5">
            <Label htmlFor="ssh-target-username">{gt`Username`}</Label>
            <Input
              id="ssh-target-username"
              value={draft.username}
              placeholder="deploy"
              onChange={(event) => update({ username: event.target.value })}
            />
          </div>
          <div className="flex min-w-0 flex-col gap-1.5">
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
          <div className="flex min-w-0 flex-col gap-1.5 sm:col-span-2">
            <Label htmlFor="ssh-target-identity">{gt`Identity file`}</Label>
            <Input
              id="ssh-target-identity"
              value={draft.identityFile}
              placeholder={gt`~/.ssh/id_ed25519 (leave empty for SSH agent)`}
              onChange={(event) => update({ identityFile: event.target.value })}
            />
            <p className="text-xs text-muted-foreground">
              {gt`Optional. SSH agent is used by default.`}
            </p>
          </div>
        </div>
        {error && <p className="text-xs break-words text-destructive-foreground">{error}</p>}
      </DialogPanel>
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onClose}>
          {gt`Cancel`}
        </Button>
        <Button type="submit" disabled={saving}>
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
      <DialogPopup className="max-w-xl">
        <HostForm {...props} />
      </DialogPopup>
    </Dialog>
  );
}
