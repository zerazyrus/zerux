import { useNavigate } from "@tanstack/react-router";
import { scopedProjectKey, scopeProjectRef } from "@zerux/client-runtime/environment";
import { readLastUsedProjectKey } from "~/hooks/useHandleNewThread";
import { useProjects } from "~/state/entities";
import { useState } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { toast } from "../toast";
import { translate } from "./pms-i18n";
import { Button } from "../ui/button";
import { Input } from "../ui/field";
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
        toast.success(translate("taken", "Started {{item}}", { item: taken.number }));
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
      className="flex flex-col gap-2 rounded-md border border-border/60 bg-muted/30 p-3 text-[13px]"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <div className="flex gap-1">
        {(
          [
            ["worktree", translate("placeWorktree", "New worktree")],
            ["main", translate("placeMain", "Main checkout")],
            ["none", translate("placeNone", "No workspace")],
          ] as const
        ).map(([value, label]) => (
          <Button
            key={value}
            type="button"
            size="sm"
            variant={place === value ? "secondary" : "ghost"}
            className="flex-1"
            onClick={() => setPlace(value)}
          >
            {label}
          </Button>
        ))}
      </div>
      {place !== "none" ? (
        <>
          <PmsPicker
            value={projectKey}
            onChange={setProjectKey}
            placeholder={translate("pickRepo", "Choose a project")}
            options={projects.map(({ key, project }) => ({ value: key, label: project.title }))}
            className="w-full"
          />
          {place === "worktree" ? (
            <Input
              value={branch}
              onChange={(event) => setBranch(event.target.value)}
              aria-label={translate("branch", "Branch")}
              className="h-8 font-mono text-[13px]"
            />
          ) : (
            <p className="text-muted-foreground">
              {translate(
                "mainHint",
                "The agent works in the project folder on its current branch.",
              )}
            </p>
          )}
        </>
      ) : null}
      {detail.kind === "ticket" ? (
        <label className="flex items-center gap-2 text-muted-foreground">
          <input
            type="checkbox"
            checked={createTask}
            onChange={(event) => setCreateTask(event.target.checked)}
          />
          {translate("createTask", "Create a linked task to log time on")}
        </label>
      ) : null}
      {taskTypes ? (
        <PmsPicker
          value={taskType}
          onChange={setTaskType}
          placeholder={translate("taskType", "Task type")}
          options={taskTypes}
          className="w-full"
        />
      ) : null}
      {fields.length > 0 ? (
        <PmsFieldForm fields={fields} values={values} onChange={setValues} ticketUrl={detail.url} />
      ) : null}
      {error ? <p className="break-words text-destructive">{error}</p> : null}
      <div className="flex justify-end gap-1">
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          {translate("cancel", "Cancel")}
        </Button>
        <Button type="submit" size="sm" disabled={!ready}>
          {busy ? <Loader2 className="size-4 animate-spin" /> : null}
          {translate("start", "Start")}
        </Button>
      </div>
    </form>
  );
}
