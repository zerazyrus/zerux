import { resolveFilesystemReadAccess } from "@zerux/client-runtime/state/filesystem";
import { isScratchProject } from "@zerux/client-runtime/state/projects";
import type { EnvironmentProject } from "@zerux/client-runtime/state/shell";
import type { ProjectReadFileResult } from "@zerux/contracts/project";
import { DEFAULT_SERVER_SETTINGS } from "@zerux/contracts/settings";
import { ZERUX_PROJECT_FILE_NAME } from "@zerux/contracts/zeruxProjectFile";
import { resolveNewThreadEnvMode, resolveProjectSettings } from "@zerux/shared/projectSettings";
import { parseZeruxProjectFile } from "@zerux/shared/zeruxProjectFile";

import { useMessages } from "gt-react-native";

import { useEnvironmentServerConfig } from "../../state/entities";
import { useEnvironmentConnection } from "../../state/presentation";
import { useProjectHasThreads } from "../../state/project-has-threads";
import { projectEnvironment } from "../../state/projects";
import { useEnvironmentQuery } from "../../state/query";
import { environmentSession } from "../../state/session";

/**
 * A project's new-task defaults: server settings merged with its zerux.json. The
 * new-task flow and the home pending-drafts list both read the default
 * workspace mode here, so a draft that never picked one shows what it sends.
 * Every read is a shared per-environment or per-project atom.
 */
export function useNewTaskProjectDefaults(project: EnvironmentProject | null) {
  const m = useMessages();
  const serverConfig = useEnvironmentServerConfig(project?.environmentId ?? null);
  const isScratch =
    project !== null && isScratchProject(project, serverConfig?.scratchWorkspaceRoot);
  const hasWorkspace = project !== null && project.workspaceRoot !== "";
  const fileAccessSession = useEnvironmentQuery(
    hasWorkspace ? environmentSession.sessionStateAtom(project.environmentId) : null,
  );
  const fileEnvironment = useEnvironmentConnection(project?.environmentId ?? null);
  const fileAccess = resolveFilesystemReadAccess(
    {
      isCatalogReady: fileEnvironment.isReady,
      connection: fileEnvironment.connection,
      session: fileAccessSession.data,
      sessionError: fileAccessSession.error,
    },
    m,
  );
  const fileAccessPending = hasWorkspace && fileAccess.isPending;
  const zeruxProjectFileQuery = useEnvironmentQuery(
    fileAccess.canReadFiles && hasWorkspace
      ? projectEnvironment.readFile({
          environmentId: project.environmentId,
          input: {
            cwd: project.workspaceRoot,
            relativePath: ZERUX_PROJECT_FILE_NAME,
            allowMissing: true,
          },
        })
      : null,
  );
  const zeruxProjectFileData = zeruxProjectFileQuery.data as ProjectReadFileResult | null;
  const zeruxProjectFile =
    zeruxProjectFileData === null ||
    zeruxProjectFileData.exists === false ||
    zeruxProjectFileData.truncated
      ? null
      : parseZeruxProjectFile(zeruxProjectFileData.contents);
  const projectSettings = resolveProjectSettings(
    serverConfig?.settings ?? DEFAULT_SERVER_SETTINGS,
    project?.id ?? null,
    project,
    zeruxProjectFile,
  );
  const projectHasThreads = useProjectHasThreads(project);
  const defaultWorkspaceMode = isScratch
    ? "local"
    : resolveNewThreadEnvMode({
        projectSettings,
        workspaceRoot: project?.workspaceRoot ?? null,
        newProjectsRoot: serverConfig?.newProjectsRoot,
        projectHasThreads,
      });
  // While zerux.json loads, the environment default is provisional; zerux.json may replace it.
  const defaultWorkspaceModeSettled =
    projectSettings.sources.defaultThreadEnvMode !== "environment" ||
    (!zeruxProjectFileQuery.isPending && !fileAccessPending);
  const retryFailedProjectFile = () => {
    if (zeruxProjectFileQuery.error !== null && !zeruxProjectFileQuery.isPending) {
      zeruxProjectFileQuery.refresh();
    }
  };
  return {
    serverConfig,
    isScratch,
    projectSettings,
    defaultWorkspaceMode,
    defaultWorkspaceModeSettled,
    retryFailedProjectFile,
  };
}
