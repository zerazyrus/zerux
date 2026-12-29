import { ChevronDownIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  SettingResetButton,
  SettingsRow,
  SettingsSection,
} from "~/components/settings/settingsLayout";
import { useSearchableSetting } from "~/components/settings/settingsSearch";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { Collapsible, CollapsibleContent } from "~/components/ui/collapsible";
import { Input } from "~/components/ui/input";
import { Label } from "~/components/ui/label";
import { Spinner } from "~/components/ui/spinner";
import { Switch } from "~/components/ui/switch";
import { Textarea } from "~/components/ui/textarea";
import { cn } from "~/lib/utils";
import { useEnvironmentConnected, usePrimaryEnvironmentId } from "~/state/environments";
import { CloudGoIcon } from "./CloudGoIcon";
import { PmsAgentSkillSetting } from "./pms-agent-skill-setting";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { pmsText } from "./pms-text";
import type { PmsAccountInput, PmsStatus } from "./pms-types";
import { DEFAULT_PMS_WORKFLOW, loadPmsWorkflow, savePmsWorkflow } from "./pms-workflow";

const DEFAULT_BASE_URL = "https://pms.cloudgo.vn";

function AccountForm({ status, onSaved }: { status: PmsStatus; onSaved: () => void }) {
  const connect = usePmsStore((s) => s.connect);
  const disconnect = usePmsStore((s) => s.disconnect);
  const connectFromSkillConfig = usePmsStore((s) => s.connectFromSkillConfig);
  const [values, setValues] = useState<PmsAccountInput>({
    baseUrl: status.state === "not-configured" ? DEFAULT_BASE_URL : status.baseUrl,
    username: status.state === "not-configured" ? "" : status.username,
    password: "",
    accessKey: "",
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const complete = Object.values(values).every((value) => value.trim());

  const run = (action: () => Promise<void>): void => {
    setSaving(true);
    setError(null);
    action()
      .then(onSaved)
      .catch((err: unknown) => setError(pmsErrorText(err)))
      .finally(() => setSaving(false));
  };
  const field = (key: keyof PmsAccountInput, label: string, type = "text") => (
    <div className="grid gap-1.5">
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
      className="grid gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        run(() => connect(values));
      }}
    >
      <fieldset disabled={saving} className="contents">
        <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">
          {pmsText(
            "The password signs in to PMS and the access key reads its OpenAPI. Both are checked first, then kept in this computer's keychain.",
          )}
        </p>
        <div className="grid gap-3 sm:grid-cols-2">
          {field("baseUrl", pmsText("PMS URL"))}
          {field("username", pmsText("Username"))}
          {field("password", pmsText("Password"), "password")}
          {field("accessKey", pmsText("OpenAPI access key"), "password")}
        </div>
        <div className="flex items-center justify-between gap-3">
          <p
            className={cn(
              "text-xs",
              error ? "text-destructive-foreground" : "text-muted-foreground",
            )}
          >
            {error ??
              (status.state === "not-configured" && status.skillConfigFound
                ? pmsText("Found the account of the /pms agent skill on this computer.")
                : null)}
          </p>
          <div className="flex shrink-0 gap-2">
            {status.state === "not-configured" ? (
              status.skillConfigFound ? (
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() => run(connectFromSkillConfig)}
                >
                  {pmsText("Use this account")}
                </Button>
              ) : null
            ) : (
              <Button type="button" size="xs" variant="outline" onClick={() => run(disconnect)}>
                {pmsText("Disconnect")}
              </Button>
            )}
            <Button type="submit" size="xs" disabled={!complete}>
              {saving ? <Spinner aria-hidden /> : null}
              {pmsText("Verify & connect")}
            </Button>
          </div>
        </div>
      </fieldset>
    </form>
  );
}

/** The service as one row that opens on its account, like the Source Control providers. */
function PmsServiceRow({ status }: { status: PmsStatus | null }) {
  // Null follows the account: open while there is none to use.
  const [toggled, setToggled] = useState<boolean | null>(null);
  const connected = status?.state === "connected";
  const open = status !== null && (toggled ?? !connected);
  return (
    <div className="transition-colors first:rounded-t-xl last:rounded-b-xl hover:bg-muted/20">
      <div className="flex items-center justify-between gap-3 px-3 py-3 sm:px-4">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <span className="relative inline-flex size-5 shrink-0 items-center justify-center">
              <CloudGoIcon className="size-4.5" />
              <span
                aria-hidden
                className={cn(
                  "pointer-events-none absolute -top-0.5 -left-0.5 size-2 rounded-full ring-2 ring-background",
                  connected ? "bg-success" : status === null ? "bg-muted-foreground" : "bg-warning",
                )}
              />
            </span>
            <span className="truncate text-sm font-medium text-foreground">CloudGO PMS</span>
            {status === null ? null : (
              <Badge size="sm" variant={connected ? "success" : "warning"}>
                {connected
                  ? pmsText("Connected")
                  : status.state === "error"
                    ? pmsText("Cannot reach PMS")
                    : pmsText("Not connected")}
              </Badge>
            )}
          </div>
          <p className="text-xs leading-normal break-words text-muted-foreground/80">
            {status === null
              ? pmsText("Checking...")
              : status.state === "connected"
                ? pmsText("{{name}} ({{username}}) on {{url}}", {
                    name: status.userName,
                    username: status.username,
                    url: status.baseUrl,
                  })
                : status.state === "error"
                  ? status.message
                  : pmsText(
                      "Browse tickets and tasks, move their status, log time and start workspaces from them.",
                    )}
          </p>
        </div>
        <Button
          size="icon-xs"
          variant="ghost-muted"
          disabled={status === null}
          aria-expanded={open}
          aria-label={pmsText("Toggle account details")}
          onClick={() => setToggled(!open)}
        >
          <ChevronDownIcon className={cn("size-3.5 transition-transform", open && "rotate-180")} />
        </Button>
      </div>
      {status === null ? null : (
        <Collapsible open={open}>
          <CollapsibleContent>
            <div className="px-3 pt-1 pb-4 sm:px-4">
              <AccountForm key={status.state} status={status} onSaved={() => setToggled(null)} />
            </div>
          </CollapsibleContent>
        </Collapsible>
      )}
    </div>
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
function WorkflowSetting() {
  const [saved, setSaved] = useState(loadPmsWorkflow);
  const edited = useRef(false);
  // Remounts the textarea on every save: a blanked text falls back to the one already saved.
  const [revision, setRevision] = useState(0);
  const save = (text: string): void => {
    savePmsWorkflow(text);
    setRevision((current) => current + 1);
    setSaved(loadPmsWorkflow());
  };
  return (
    <SettingsRow
      title={pmsText("Agent workflow")}
      description={pmsText("Added to the prompt of every agent started from a PMS ticket or task.")}
      resetAction={
        saved === DEFAULT_PMS_WORKFLOW ? null : (
          <SettingResetButton
            ariaLabel={pmsText("Reset agent workflow to default")}
            onClick={() => save(DEFAULT_PMS_WORKFLOW)}
          />
        )
      }
    >
      <div className="mt-3 max-w-2xl pb-3.5">
        <Textarea
          key={revision}
          aria-label={pmsText("Agent workflow")}
          rows={4}
          defaultValue={saved}
          onChange={() => {
            edited.current = true;
          }}
          onBlur={(event) => {
            if (edited.current) save(event.target.value);
            edited.current = false;
          }}
        />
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

  useEffect(() => {
    if (ready) void loadStatus();
  }, [ready, loadStatus]);

  return (
    <>
      <SettingsSection {...searchableSetting("integrations-pms")} title={pmsText("Services")}>
        <PmsServiceRow status={status} />
        {status?.state === "connected" ? <PmsAgentSkillSetting /> : null}
      </SettingsSection>
      {status?.state === "connected" ? (
        <>
          <SettingsSection title={pmsText("Tickets and tasks")}>
            <ViewOthersSetting />
          </SettingsSection>
          <SettingsSection title={pmsText("Agents")}>
            <WorkflowSetting />
          </SettingsSection>
        </>
      ) : null}
    </>
  );
}
