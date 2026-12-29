import { useGT } from "gt-react";
import { useState } from "react";
import { failureText } from "../call";
import { toast } from "../toast";
import { Button } from "../ui/button";
import { Input } from "../ui/field";
import type {
  GitGraphAction,
  GitGraphConfigScope,
  GitGraphRepoInfo,
  GitGraphRepoSettings,
} from "./git-graph-types";

type UserDraft = { name: string; email: string; scope: GitGraphConfigScope };

export function GitGraphUserSection({
  info,
  busy,
  onRun,
}: {
  info: GitGraphRepoInfo | null;
  busy: boolean;
  onRun: (action: GitGraphAction) => Promise<boolean>;
}) {
  const gt = useGT();
  const [draft, setDraft] = useState<UserDraft | null>(null);
  if (draft) {
    return (
      <form
        className="grid grid-cols-[6rem_1fr] items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void onRun({ kind: "setUser", ...draft }).then((ok) => (ok ? setDraft(null) : undefined));
        }}
      >
        <span className="text-muted-foreground">{gt`Name`}</span>
        <Input
          autoFocus
          value={draft.name}
          onChange={(event) => setDraft({ ...draft, name: event.target.value })}
        />
        <span className="text-muted-foreground">{gt`Email`}</span>
        <Input
          value={draft.email}
          onChange={(event) => setDraft({ ...draft, email: event.target.value })}
        />
        <span className="text-muted-foreground">{gt`Scope`}</span>
        <div className="flex gap-1">
          {(["local", "global"] as const).map((scope) => (
            <Button
              key={scope}
              type="button"
              size="xs"
              variant={draft.scope === scope ? "default" : "outline"}
              onClick={() => setDraft({ ...draft, scope })}
            >
              {scope === "local" ? gt`This repository` : gt`Global (all repositories)`}
            </Button>
          ))}
        </div>
        <div className="col-span-2 flex justify-end gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => setDraft(null)}
          >
            {gt`Cancel`}
          </Button>
          <Button
            type="submit"
            size="sm"
            disabled={busy || !draft.name.trim() || !draft.email.trim()}
          >
            {gt`Save user`}
          </Button>
        </div>
      </form>
    );
  }
  return (
    <div className="flex items-center gap-3">
      <span className="min-w-0 flex-1 truncate" data-testid="git-graph-settings-user">
        {info?.userName || info?.userEmail ? (
          <>
            {`${info.userName ?? ""} <${info.userEmail ?? ""}>`}{" "}
            <span className="text-muted-foreground">
              ({info.userScope === "local" ? gt`This repository` : gt`Global (all repositories)`})
            </span>
          </>
        ) : (
          <span className="text-muted-foreground">{gt`Not set`}</span>
        )}
      </span>
      <Button
        type="button"
        variant="outline"
        size="xs"
        disabled={busy || !info}
        onClick={() =>
          setDraft({
            name: info?.userName ?? "",
            email: info?.userEmail ?? "",
            scope: info?.userScope ?? "local",
          })
        }
      >
        {gt`Edit`}
      </Button>
      {info?.userScope === "local" ? (
        <Button
          type="button"
          variant="ghost"
          size="xs"
          disabled={busy}
          onClick={() => void onRun({ kind: "unsetUser", scope: "local" })}
        >
          {gt`Use global user`}
        </Button>
      ) : null}
    </div>
  );
}

export function GitGraphIssueLinkingSection({
  settings,
  onSave,
}: {
  settings: GitGraphRepoSettings;
  onSave: (patch: Partial<GitGraphRepoSettings>) => void;
}) {
  const gt = useGT();
  const [regex, setRegex] = useState(settings.issueLinking?.issueRegex ?? "");
  const [url, setUrl] = useState(settings.issueLinking?.issueUrl ?? "");
  const save = (): void => {
    try {
      new RegExp(regex, "g");
    } catch (error) {
      toast.error(gt`Invalid regular expression`, {
        description: failureText(error),
      });
      return;
    }
    onSave({ issueLinking: { issueRegex: regex, issueUrl: url.trim() } });
  };
  return (
    <form
      className="grid grid-cols-[6rem_1fr] items-center gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        save();
      }}
    >
      <span className="text-muted-foreground">{gt`Issue regex`}</span>
      <Input
        value={regex}
        placeholder={"#(\\d+)"}
        onChange={(event) => setRegex(event.target.value)}
      />
      <span className="text-muted-foreground">{gt`Issue URL`}</span>
      <Input
        value={url}
        placeholder={"https://gitlab.com/group/project/-/issues/$1"}
        onChange={(event) => setUrl(event.target.value)}
      />
      <div className="col-span-2 flex justify-end gap-2">
        {settings.issueLinking ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => {
              setRegex("");
              setUrl("");
              onSave({ issueLinking: null });
            }}
          >
            {gt`Remove`}
          </Button>
        ) : null}
        <Button type="submit" size="sm" disabled={!regex || !/^https?:\/\//i.test(url.trim())}>
          {gt`Save issue linking`}
        </Button>
      </div>
    </form>
  );
}
