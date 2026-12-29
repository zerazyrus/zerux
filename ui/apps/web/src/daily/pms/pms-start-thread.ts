import { scopeThreadRef } from "@zerux/client-runtime/environment";
import { atomCommandFailureMessage, runAtomCommand } from "@zerux/client-runtime/state/runtime";
import type { EnvironmentProject } from "@zerux/client-runtime/state/shell";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import type { ModelSelection } from "@zerux/contracts/modelSelection";
import { resolveDefaultWorktreeBaseBranch } from "~/components/BranchToolbar.logic";
import { vcsEnvironment } from "~/state/vcs";
import { DEFAULT_INTERACTION_MODE } from "~/types";
import { DEFAULT_SERVER_SETTINGS } from "@zerux/contracts/settings";
import { resolveProjectSettings } from "@zerux/shared/projectSettings";

import { newMessageId, newThreadId } from "~/lib/utils";
import { resolveProjectDefaultProviderModelSelection } from "~/providerInstances";
import { useRightPanelStore } from "~/rightPanelStore";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { readThreadShells } from "~/state/entities";
import { environmentServerConfigsAtom } from "~/state/server";
import { threadEnvironment } from "~/state/threads";
import { ensureWorktreeLayoutApproved } from "~/worktreeLayoutApproval";
import { pms } from "./pms-api";
import { usePmsLinks } from "./pms-task-links";
import type { PmsItemDetail } from "./pms-types";
import { pmsAgentPrompt } from "./pms-workspace-link";

/** The model a new thread of the project gets: its default, else the one last used in it. */
function modelFor(project: EnvironmentProject): ModelSelection | null {
  const config = appAtomRegistry.get(environmentServerConfigsAtom).get(project.environmentId);
  const settings = config?.settings ?? DEFAULT_SERVER_SETTINGS;
  const latest = readThreadShells()
    .filter(
      (thread) => thread.environmentId === project.environmentId && thread.projectId === project.id,
    )
    .toSorted((a, b) => String(b.createdAt).localeCompare(String(a.createdAt)))[0];
  return (
    resolveProjectSettings(settings, project.id, project).settings.defaultModelSelection ??
    latest?.modelSelection ??
    resolveProjectDefaultProviderModelSelection(config?.providers ?? [], settings, project.id)
  );
}

/**
 * Starts an agent on a ticket or task: in a new worktree on `branch`, or in the project's own
 * folder when `branch` is null. Null when the user turned the worktree's setup down.
 */
export async function startPmsThread(
  item: PmsItemDetail,
  project: EnvironmentProject,
  branch: string | null,
): Promise<ScopedThreadRef | null> {
  const { environmentId } = project;
  const modelSelection = modelFor(project);
  if (modelSelection === null) throw new Error("No agent is ready in Settings.");
  let baseBranch: string | null = null;
  if (branch !== null) {
    const approval = await ensureWorktreeLayoutApproved({
      environmentId,
      projectId: project.id,
      projectTitle: project.title,
    });
    if (approval.status === "cancelled") return null;
    if (approval.status === "blocked") throw new Error(approval.message);
    const refs = await runAtomCommand(appAtomRegistry, vcsEnvironment.readRefs, {
      environmentId,
      input: { cwd: project.workspaceRoot },
    });
    if (refs._tag === "Failure") throw new Error(atomCommandFailureMessage(refs));
    baseBranch = resolveDefaultWorktreeBaseBranch(refs.value.refs);
    if (baseBranch === null)
      throw new Error("The project has no branch to create a worktree from.");
  }
  const config = appAtomRegistry.get(environmentServerConfigsAtom).get(environmentId);
  const { settings } = resolveProjectSettings(
    config?.settings ?? DEFAULT_SERVER_SETTINGS,
    project.id,
    project,
  );
  const { command } = await pms.agentSetup();
  const threadId = newThreadId();
  const createdAt = new Date().toISOString();
  const runtimeMode = settings.defaultRuntimeMode;
  const result = await runAtomCommand(appAtomRegistry, threadEnvironment.startTurn, {
    environmentId,
    input: {
      threadId,
      message: {
        messageId: newMessageId(),
        role: "user",
        text: pmsAgentPrompt(item, command),
        attachments: [],
      },
      modelSelection,
      runtimeMode,
      interactionMode: DEFAULT_INTERACTION_MODE,
      bootstrap: {
        createThread: {
          projectId: project.id,
          title: `${item.number} ${item.title}`.trim(),
          modelSelection,
          runtimeMode,
          interactionMode: DEFAULT_INTERACTION_MODE,
          branch: null,
          worktreePath: null,
          createdAt,
        },
        ...(branch === null || baseBranch === null
          ? {}
          : {
              prepareWorktree: {
                projectCwd: project.workspaceRoot,
                baseBranch,
                branch,
                ...(settings.newWorktreesStartFromOrigin ? { startFromOrigin: true } : {}),
              },
              runSetupScript: true,
            }),
      },
      createdAt,
    },
  });
  if (result._tag === "Failure") throw new Error(atomCommandFailureMessage(result));
  const threadRef = scopeThreadRef(environmentId, threadId);
  usePmsLinks.getState().link(threadRef, item);
  useRightPanelStore.getState().open(threadRef, "task");
  return threadRef;
}
