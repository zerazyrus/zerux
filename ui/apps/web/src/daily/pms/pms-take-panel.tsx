import { useNavigate } from "@tanstack/react-router";
import { scopedProjectKey, scopeProjectRef } from "@zerux/client-runtime/environment";
import { readLastUsedProjectKey } from "~/hooks/useHandleNewThread";
import { useProjects } from "~/state/entities";
import { useState } from "react";
import { pms } from "./pms-api";
import { toast } from "../toast";
import { pmsText } from "./pms-text";
import { Button } from "~/components/ui/button";
import { Checkbox } from "~/components/ui/checkbox";
import { Label } from "~/components/ui/label";
import { Toggle, ToggleGroup } from "~/components/ui/toggle-group";
import { Input } from "~/components/ui/input";
import { Spinner } from "~/components/ui/spinner";

import { PmsPicker } from "./pms-picker";
import type { PmsFormField, PmsItemDetail, PmsStatusOption } from "./pms-types";
import { usePmsLinks } from "./pms-task-links";
import { startPmsThread } from "./pms-start-thread";
import { PmsFieldForm, pmsFieldsFilled } from "./pms-field-form";
import { pmsErrorText } from "./pms-store";
import { pmsBranchName } from "./pms-workspace-link";

type WorkPlace = "worktree" | "main" | "none";

/**
 * "Start" on a ticket, the `/pms ticket take` flow: In Progress, Người xử lý = me, a linked
 * ProjectTask, then an agent on the ticket either in a new git-flow worktree or in the repo's own
 * checkout (some fixes must be made on master directly).
 */
export function PmsTakePanel({
  detail,
  onTaken,
  onClose,
}: {
  detail: PmsItemDetail;
  onTaken: (next: PmsItemDetail) => void;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const projects = useProjects().map((project) => ({
    project,
    key: scopedProjectKey(scopeProjectRef(project.environmentId, project.id)),
  }));
  const links = usePmsLinks();
  const [place, setPlace] = useState<WorkPlace>("worktree");
  const [projectKey, setProjectKey] = useState<string>(
    () =>
      [detail.projectId && links.projects[detail.projectId], readLastUsedProjectKey()].find((key) =>
        projects.some((entry) => entry.key === key),
      ) ??
      projects[0]?.key ??
      "",
  );
  const [branch, setBranch] = useState(() => pmsBranchName(detail, detail.category));
  const [createTask, setCreateTask] = useState(true);
  const [fields, setFields] = useState<PmsFormField[]>([]);
  const [values, setValues] = useState<Record<string, string>>({});
  const [taskTypes, setTaskTypes] = useState<PmsStatusOption[] | null>(null);
  const [taskType, setTaskType] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const chosen = projects.find((entry) => entry.key === projectKey)?.project;
  const ready =
    !busy &&
    pmsFieldsFilled(fields, values) &&
    (taskTypes === null || taskType !== "") &&
    (place === "none" || (chosen !== undefined && (place === "main" || branch.trim() !== "")));

  const launch = async (taken: PmsItemDetail): Promise<void> => {
    if (place === "none" || !chosen) {
      return;
    }
    links.rememberProject(detail.projectId, projectKey);
    const threadRef = await startPmsThread(
      taken,
      chosen,
      place === "worktree" ? branch.trim() : null,
    );
    if (threadRef) {
      await navigate({ to: "/$environmentId/$threadId", params: threadRef });
    }
  };

  const submit = async (): Promise<void> => {
    setBusy(true);
    setError(null);
    const attempt = async () => {
      try {
        let taken = detail;
        if (detail.kind === "ticket") {
          const result = await pms.takeTicket({
            ticketId: detail.id,
            fields: values,
            taskType: taskType || null,
            createTask,
          });
          if (result.needs === "fields") {
            setFields(result.fields);
            return;
          }
          if (result.needs === "taskType") {
            setTaskTypes(result.options);
            return;
          }
          taken = result.detail;
          onTaken(taken);
        } else if (detail.status !== "In Progress") {
          taken = await pms.setStatus({
            kind: "task",
            id: detail.id,
            status: "In Progress",
          });
          onTaken(taken);
        }
        await launch(taken);
        toast.success(pmsText("Started {{item}}", { item: taken.number }));
        onClose();
      } catch (err) {
        setError(pmsErrorText(err));
      }
    };
    await attempt();
    setBusy(false);
  };

  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <ToggleGroup
        value={[place]}
        aria-label={pmsText("Where the agent works")}
        onValueChange={([next]) => {
          if (next === "worktree" || next === "main" || next === "none") setPlace(next);
        }}
      >
        <Toggle value="worktree">{pmsText("New worktree")}</Toggle>
        <Toggle value="main">{pmsText("Local checkout")}</Toggle>
        <Toggle value="none">{pmsText("No workspace")}</Toggle>
      </ToggleGroup>
      {place !== "none" ? (
        <>
          <PmsPicker
            value={projectKey}
            onChange={setProjectKey}
            placeholder={pmsText("Choose a project")}
            options={projects.map(({ key, project }) => ({ value: key, label: project.title }))}
            className="w-full"
          />
          {place === "worktree" ? (
            <Input
              value={branch}
              onChange={(event) => setBranch(event.target.value)}
              aria-label={pmsText("Branch")}
              size="sm"
              font="mono"
            />
          ) : (
            <p className="text-xs text-muted-foreground">
              {pmsText("The agent works in the project folder on its current branch.")}
            </p>
          )}
        </>
      ) : null}
      {detail.kind === "ticket" ? (
        <Label className="font-normal">
          <Checkbox checked={createTask} onCheckedChange={(checked) => setCreateTask(checked)} />
          {pmsText("Create a linked task to log time on")}
        </Label>
      ) : null}
      {taskTypes ? (
        <PmsPicker
          value={taskType}
          onChange={setTaskType}
          placeholder={pmsText("Task type")}
          options={taskTypes}
          className="w-full"
        />
      ) : null}
      {fields.length > 0 ? (
        <PmsFieldForm fields={fields} values={values} onChange={setValues} ticketUrl={detail.url} />
      ) : null}
      {error ? <p className="text-xs break-words text-destructive-foreground">{error}</p> : null}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" size="sm" onClick={onClose}>
          {pmsText("Cancel")}
        </Button>
        <Button type="submit" size="sm" disabled={!ready}>
          {busy ? <Spinner /> : null}
          {pmsText("Start")}
        </Button>
      </div>
    </form>
  );
}
