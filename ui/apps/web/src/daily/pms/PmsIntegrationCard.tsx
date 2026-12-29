import { useEffect, useState } from "react";

import { SettingsRow, SettingsSection } from "~/components/settings/settingsLayout";
import { useSearchableSetting } from "~/components/settings/settingsSearch";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Label } from "~/components/ui/label";
import { Spinner } from "~/components/ui/spinner";
import { Switch } from "~/components/ui/switch";
import { Textarea } from "~/components/ui/textarea";
import { useEnvironmentConnected, usePrimaryEnvironmentId } from "~/state/environments";
import { toast } from "../toast";
import { PmsAgentSkillSetting } from "./pms-agent-skill-setting";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { pmsText } from "./pms-text";
import type { PmsAccountInput } from "./pms-types";
import { DEFAULT_PMS_WORKFLOW, loadPmsWorkflow, savePmsWorkflow } from "./pms-workflow";

const DEFAULT_BASE_URL = "https://pms.cloudgo.vn";

/** `onCancel` is set while a connected account is being changed. */
function AccountForm({ onCancel }: { onCancel: (() => void) | null }) {
  const connect = usePmsStore((s) => s.connect);
  const [values, setValues] = useState<PmsAccountInput>({
    baseUrl: DEFAULT_BASE_URL,
    username: "",
    password: "",
    accessKey: "",
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const complete = Object.values(values).every((value) => value.trim());

  const field = (key: keyof PmsAccountInput, label: string, type = "text") => (
    <div className="flex min-w-0 flex-col gap-1.5">
      <Label htmlFor={`pms-${key}`}>{label}</Label>
      <Input
        id={`pms-${key}`}
        type={type}
        size="sm"
        autoComplete="off"
        spellCheck={false}
        value={values[key]}
        onChange={(event) => setValues((v) => ({ ...v, [key]: event.target.value }))}
      />
    </div>
  );

  return (
    <form
      className="mt-3 flex max-w-2xl flex-col gap-3 pb-2"
      onSubmit={(event) => {
        event.preventDefault();
        setSaving(true);
        setError(null);
        connect(values)
          .catch((err: unknown) => setError(pmsErrorText(err)))
          .finally(() => setSaving(false));
      }}
    >
      <div className="grid gap-3 @min-[32rem]/settings-row:grid-cols-2">
        {field("baseUrl", pmsText("PMS URL"))}
        {field("username", pmsText("Username"))}
        {field("password", pmsText("Password"), "password")}
        {field("accessKey", pmsText("OpenAPI access key"), "password")}
      </div>
      {error ? <p className="text-xs text-destructive-foreground">{error}</p> : null}
      <div className="flex justify-end gap-2">
        {onCancel ? (
          <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
            {pmsText("Cancel")}
          </Button>
        ) : null}
        <Button type="submit" size="sm" disabled={saving || !complete}>
          {saving ? <Spinner aria-hidden /> : null}
          {pmsText("Verify & connect")}
        </Button>
      </div>
    </form>
  );
}

/** Off by default: each person sees only their own tickets until they turn this on. */
function ViewOthersSetting() {
  const viewOthers = usePmsStore((s) => s.viewOthers);
  const setViewOthers = usePmsStore((s) => s.setViewOthers);
  return (
    <SettingsRow
      title={pmsText("View other employees' tickets")}
      description={pmsText(
        "Adds an employee picker to My work, Tickets and Tasks. My work of others follows PMS: only Ticket Dashboard managers get it.",
      )}
      control={
        <Switch
          aria-label={pmsText("View other employees' tickets")}
          checked={viewOthers}
          onCheckedChange={setViewOthers}
        />
      }
    />
  );
}

/** The steps every agent started from a PMS ticket or task follows; teams rewrite it for their process. */
function WorkflowEditor() {
  const [saved, setSaved] = useState(loadPmsWorkflow);
  const [text, setText] = useState(saved);
  return (
    <SettingsRow
      title={pmsText("Agent workflow")}
      description={pmsText("Added to the prompt of every agent started from a PMS ticket or task.")}
    >
      <div className="mt-3 flex max-w-2xl flex-col gap-3 pb-2">
        <Textarea
          aria-label={pmsText("Agent workflow")}
          rows={10}
          value={text}
          onChange={(event) => setText(event.target.value)}
        />
        <div className="flex justify-end gap-2">
          <Button
            variant="ghost"
            size="sm"
            disabled={text === DEFAULT_PMS_WORKFLOW}
            onClick={() => setText(DEFAULT_PMS_WORKFLOW)}
          >
            {pmsText("Restore default")}
          </Button>
          <Button
            size="sm"
            disabled={text === saved}
            onClick={() => {
              savePmsWorkflow(text);
              const next = loadPmsWorkflow();
              setSaved(next);
              setText(next);
              toast.success(pmsText("Workflow saved"));
            }}
          >
            {pmsText("Save")}
          </Button>
        </div>
      </div>
    </SettingsRow>
  );
}

/** Settings → Integrations: the CloudGO PMS account and what Zerux does with it. */
export function PmsIntegrationCard() {
  const searchableSetting = useSearchableSetting();
  const status = usePmsStore((s) => s.status);
  const loadStatus = usePmsStore((s) => s.loadStatus);
  // The server answers only once its connection is up, which a reload of this page gets ahead of.
  const ready = useEnvironmentConnected(usePrimaryEnvironmentId());
  const disconnect = usePmsStore((s) => s.disconnect);
  const connectFromSkillConfig = usePmsStore((s) => s.connectFromSkillConfig);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    if (ready) void loadStatus();
  }, [ready, loadStatus]);

  const run = (action: () => Promise<void>): void => {
    setBusy(true);
    setError(null);
    action()
      .then(() => setEditing(false))
      .catch((err: unknown) => setError(pmsErrorText(err)))
      .finally(() => setBusy(false));
  };

  const connected = status?.state === "connected";
  const showForm = status !== null && (!connected || editing);
  const problem = error ?? (status?.state === "error" ? status.message : null);

  return (
    <SettingsSection {...searchableSetting("integrations-pms")}>
      <SettingsRow
        title={pmsText("Account")}
        description={
          connected
            ? pmsText("{{name}} ({{username}}) on {{url}}", {
                name: status.userName,
                username: status.username,
                url: status.baseUrl,
              })
            : pmsText(
                "Add PMS access to browse tickets and tasks, move their status, log time and start workspaces from them.",
              )
        }
        status={problem ? <span className="text-destructive-foreground">{problem}</span> : null}
        control={
          status === null ? (
            <Spinner size="sm" tone="muted" />
          ) : (
            <>
              <Badge size="sm" variant={connected ? "success" : "warning"}>
                {connected
                  ? pmsText("Connected")
                  : status.state === "error"
                    ? pmsText("Cannot reach PMS")
                    : pmsText("Not connected")}
              </Badge>
              {connected && !editing ? (
                <>
                  <Button variant="outline" size="sm" onClick={() => setEditing(true)}>
                    {pmsText("Change account")}
                  </Button>
                  <Button
                    variant="destructive-outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => run(disconnect)}
                  >
                    {pmsText("Disconnect")}
                  </Button>
                </>
              ) : null}
            </>
          )
        }
      >
        {showForm ? <AccountForm onCancel={editing ? () => setEditing(false) : null} /> : null}
      </SettingsRow>
      {status?.state === "not-configured" && status.skillConfigFound ? (
        <SettingsRow
          title={pmsText("Existing account")}
          description={pmsText("Found the account of the /pms agent skill on this computer.")}
          control={
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => run(connectFromSkillConfig)}
            >
              {busy ? <Spinner aria-hidden /> : null}
              {pmsText("Use this account")}
            </Button>
          }
        />
      ) : null}
      {connected && !editing ? (
        <>
          <ViewOthersSetting />
          <PmsAgentSkillSetting />
          <WorkflowEditor />
        </>
      ) : null}
    </SettingsSection>
  );
}
