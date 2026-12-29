import { useGT } from "gt-react";
import { useId, useState } from "react";
import { failureText } from "../call";
import { toast } from "../toast";
import { Button } from "~/components/ui/button";
import { Input, type InputProps } from "~/components/ui/input";
import { Label } from "~/components/ui/label";
import { Toggle, ToggleGroup } from "~/components/ui/toggle-group";

import type {
  GitGraphAction,
  GitGraphConfigScope,
  GitGraphRepoInfo,
  GitGraphRepoSettings,
} from "./git-graph-types";

type UserDraft = { name: string; email: string; scope: GitGraphConfigScope };

const SCOPES: readonly GitGraphConfigScope[] = ["local", "global"];

export function GitGraphSettingsInput({ label, ...props }: InputProps & { label: string }) {
  const id = useId();
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <Input id={id} size="sm" {...props} />
    </div>
  );
}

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
        className="flex flex-col gap-3 p-4"
        onSubmit={(event) => {
          event.preventDefault();
          void onRun({ kind: "setUser", ...draft }).then((ok) => (ok ? setDraft(null) : undefined));
        }}
      >
        <GitGraphSettingsInput
          label={gt`Name`}
          autoFocus
          value={draft.name}
          onChange={(event) => setDraft({ ...draft, name: event.target.value })}
        />
        <GitGraphSettingsInput
          label={gt`Email`}
          value={draft.email}
          onChange={(event) => setDraft({ ...draft, email: event.target.value })}
        />
        <div className="flex flex-col gap-1.5">
          <Label render={<span />}>{gt`Scope`}</Label>
          <ToggleGroup
            aria-label={gt`Scope`}
            value={[draft.scope]}
            onValueChange={(next) => {
              const scope = SCOPES.find((value) => value === next[0]);
              if (scope) setDraft({ ...draft, scope });
            }}
          >
            {SCOPES.map((scope) => (
              <Toggle key={scope} value={scope}>
                {scope === "local" ? gt`This repository` : gt`Global (all repositories)`}
              </Toggle>
            ))}
          </ToggleGroup>
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="outline" size="sm" disabled={busy} onClick={() => setDraft(null)}>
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
    <div className="flex items-center gap-2 px-4 py-3">
      <span className="min-w-0 flex-1 truncate text-sm" data-testid="git-graph-settings-user">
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
          variant="ghost-muted"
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
      className="flex flex-col gap-3 p-4"
      onSubmit={(event) => {
        event.preventDefault();
        save();
      }}
    >
      <GitGraphSettingsInput
        label={gt`Issue regex`}
        font="mono"
        value={regex}
        placeholder={"#(\\d+)"}
        onChange={(event) => setRegex(event.target.value)}
      />
      <GitGraphSettingsInput
        label={gt`Issue URL`}
        font="mono"
        value={url}
        placeholder={"https://gitlab.com/group/project/-/issues/$1"}
        onChange={(event) => setUrl(event.target.value)}
      />
      <div className="flex justify-end gap-2">
        {settings.issueLinking ? (
          <Button
            variant="outline"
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
