import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { useState } from "react";
import { CloudDownload, Eye, EyeOff, Pencil, Plus, Scissors, Trash2 } from "lucide-react";
import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

import { GitGraphSettingsInput } from "./git-graph-repo-settings-sections";
import type { GitGraphAction, GitGraphRemote } from "./git-graph-types";

type RemoteDraft = { original: string | null; name: string; fetchUrl: string; pushUrl: string };

function IconAction({
  label,
  onClick,
  disabled,
  children,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost-muted"
            size="icon-xs"
            aria-label={label}
            disabled={disabled}
            onClick={onClick}
          />
        }
      >
        {children}
      </TooltipTrigger>
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

function RemoteForm({
  draft,
  busy,
  onChange,
  onCancel,
  onSave,
}: {
  draft: RemoteDraft;
  busy: boolean;
  onChange: (draft: RemoteDraft) => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  const gt = useGT();
  return (
    <form
      className="flex flex-col gap-3 p-4"
      data-testid="git-graph-remote-form"
      onSubmit={(event) => {
        event.preventDefault();
        onSave();
      }}
    >
      <GitGraphSettingsInput
        label={gt`Name`}
        autoFocus
        value={draft.name}
        placeholder={"origin"}
        onChange={(event) => onChange({ ...draft, name: event.target.value })}
      />
      <GitGraphSettingsInput
        label={gt`Fetch URL`}
        font="mono"
        value={draft.fetchUrl}
        placeholder={"git@gitlab.com:group/project.git"}
        onChange={(event) => onChange({ ...draft, fetchUrl: event.target.value })}
      />
      <GitGraphSettingsInput
        label={gt`Push URL`}
        font="mono"
        value={draft.pushUrl}
        placeholder={gt`Same as fetch URL`}
        onChange={(event) => onChange({ ...draft, pushUrl: event.target.value })}
      />
      <div className="flex justify-end gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={onCancel}>
          {gt`Cancel`}
        </Button>
        <Button
          type="submit"
          size="sm"
          disabled={busy || !draft.name.trim() || !draft.fetchUrl.trim()}
        >
          {gt`Save remote`}
        </Button>
      </div>
    </form>
  );
}

export function GitGraphRemotesSection({
  remotes,
  hiddenRemotes,
  busy,
  onToggleHidden,
  onRun,
}: {
  remotes: GitGraphRemote[];
  hiddenRemotes: string[];
  busy: boolean;
  onToggleHidden: (name: string) => void;
  onRun: (action: GitGraphAction) => Promise<boolean>;
}) {
  const gt = useGT();
  const [draft, setDraft] = useState<RemoteDraft | null>(null);
  const [pendingDelete, setPendingDelete] = useState<string | null>(null);

  const saveDraft = async (): Promise<void> => {
    if (!draft) {
      return;
    }
    const name = draft.name.trim();
    const fetchUrl = draft.fetchUrl.trim();
    const pushUrl = draft.pushUrl.trim() || null;
    const ok = await onRun(
      draft.original === null
        ? { kind: "addRemote", name, fetchUrl, pushUrl }
        : { kind: "editRemote", name: draft.original, newName: name, fetchUrl, pushUrl },
    );
    if (ok) {
      setDraft(null);
    }
  };

  return (
    <>
      {remotes.length === 0 ? (
        <p className="px-4 py-3 text-sm text-muted-foreground">
          {gt`This repository has no remotes.`}
        </p>
      ) : null}
      {remotes.map((remote) => {
        const hidden = hiddenRemotes.includes(remote.name);
        return (
          <div
            key={remote.name}
            data-testid="git-graph-remote"
            className="flex items-center gap-3 px-4 py-3"
          >
            <div className="min-w-0 flex-1 text-xs text-muted-foreground">
              <div className="truncate text-sm font-medium text-foreground">{remote.name}</div>
              <div className="truncate" title={remote.fetchUrl ?? ""}>
                {gt`fetch`} <span className="font-mono">{remote.fetchUrl}</span>
              </div>
              <div className="truncate" title={remote.pushUrl ?? ""}>
                {gt`push`} <span className="font-mono">{remote.pushUrl ?? remote.fetchUrl}</span>
              </div>
            </div>
            {pendingDelete === remote.name ? (
              <div className="flex shrink-0 items-center gap-1">
                <Button
                  variant="destructive"
                  size="xs"
                  disabled={busy}
                  onClick={() =>
                    void onRun({ kind: "deleteRemote", name: remote.name }).then(() =>
                      setPendingDelete(null),
                    )
                  }
                >
                  {gt`Delete`}
                </Button>
                <Button variant="outline" size="xs" onClick={() => setPendingDelete(null)}>
                  {gt`Cancel`}
                </Button>
              </div>
            ) : (
              <div className="flex shrink-0 items-center">
                <IconAction
                  label={gt`Fetch`}
                  disabled={busy}
                  onClick={() =>
                    void onRun({ kind: "fetchRemote", name: remote.name, prune: false })
                  }
                >
                  <CloudDownload />
                </IconAction>
                <IconAction
                  label={gt`Prune stale remote branches`}
                  disabled={busy}
                  onClick={() => void onRun({ kind: "pruneRemote", name: remote.name })}
                >
                  <Scissors />
                </IconAction>
                <IconAction
                  label={hidden ? gt`Show branches in graph` : gt`Hide branches from graph`}
                  onClick={() => onToggleHidden(remote.name)}
                >
                  {hidden ? <EyeOff /> : <Eye />}
                </IconAction>
                <IconAction
                  label={gt`Edit`}
                  disabled={busy}
                  onClick={() =>
                    setDraft({
                      original: remote.name,
                      name: remote.name,
                      fetchUrl: remote.fetchUrl ?? "",
                      pushUrl:
                        remote.pushUrl && remote.pushUrl !== remote.fetchUrl ? remote.pushUrl : "",
                    })
                  }
                >
                  <Pencil />
                </IconAction>
                <IconAction
                  label={gt`Delete`}
                  disabled={busy}
                  onClick={() => setPendingDelete(remote.name)}
                >
                  <Trash2 />
                </IconAction>
              </div>
            )}
          </div>
        );
      })}
      {draft ? (
        <RemoteForm
          draft={draft}
          busy={busy}
          onChange={setDraft}
          onCancel={() => setDraft(null)}
          onSave={() => void saveDraft()}
        />
      ) : (
        <div className="px-4 py-3">
          <Button
            variant="outline"
            size="xs"
            disabled={busy}
            onClick={() => setDraft({ original: null, name: "", fetchUrl: "", pushUrl: "" })}
          >
            <Plus />
            {gt`Add remote`}
          </Button>
        </div>
      )}
    </>
  );
}
