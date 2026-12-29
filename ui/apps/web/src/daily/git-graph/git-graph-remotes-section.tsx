import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { useState } from "react";
import { CloudDownload, Eye, EyeOff, Pencil, Scissors, Trash2 } from "lucide-react";
import { Button } from "../ui/button";
import { Input } from "../ui/field";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";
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
      <TooltipTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label={label}
          disabled={disabled}
          onClick={onClick}
        >
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent side="top" sideOffset={4}>
        {label}
      </TooltipContent>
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
      className="grid grid-cols-[6rem_1fr] items-center gap-2 rounded-md border border-border p-3"
      data-testid="git-graph-remote-form"
      onSubmit={(event) => {
        event.preventDefault();
        onSave();
      }}
    >
      <span className="text-muted-foreground">{gt`Name`}</span>
      <Input
        autoFocus
        value={draft.name}
        placeholder={"origin"}
        onChange={(event) => onChange({ ...draft, name: event.target.value })}
      />
      <span className="text-muted-foreground">{gt`Fetch URL`}</span>
      <Input
        value={draft.fetchUrl}
        placeholder={"git@gitlab.com:group/project.git"}
        onChange={(event) => onChange({ ...draft, fetchUrl: event.target.value })}
      />
      <span className="text-muted-foreground">{gt`Push URL`}</span>
      <Input
        value={draft.pushUrl}
        placeholder={gt`Same as fetch URL`}
        onChange={(event) => onChange({ ...draft, pushUrl: event.target.value })}
      />
      <div className="col-span-2 flex justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onCancel}>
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
    <div className="flex flex-col gap-2">
      {remotes.length === 0 ? (
        <span className="text-muted-foreground">{gt`This repository has no remotes.`}</span>
      ) : null}
      {remotes.map((remote) => {
        const hidden = hiddenRemotes.includes(remote.name);
        return (
          <div
            key={remote.name}
            data-testid="git-graph-remote"
            className="grid grid-cols-[8rem_1fr_auto] items-center gap-2 rounded-md border border-border px-3 py-2"
          >
            <span className="truncate font-bold">{remote.name}</span>
            <div className="min-w-0 font-mono text-[12px] leading-5">
              <div className="truncate" title={remote.fetchUrl ?? ""}>
                <span className="text-muted-foreground">{gt`fetch`} </span>
                {remote.fetchUrl}
              </div>
              <div className="truncate" title={remote.pushUrl ?? ""}>
                <span className="text-muted-foreground">{gt`push`} </span>
                {remote.pushUrl ?? remote.fetchUrl}
              </div>
            </div>
            {pendingDelete === remote.name ? (
              <div className="flex items-center gap-1">
                <Button
                  type="button"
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
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  onClick={() => setPendingDelete(null)}
                >
                  {gt`Cancel`}
                </Button>
              </div>
            ) : (
              <div className="flex items-center">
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
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => setDraft({ original: null, name: "", fetchUrl: "", pushUrl: "" })}
          >
            {gt`Add remote`}
          </Button>
        </div>
      )}
    </div>
  );
}
