import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { scopeProjectRef } from "@zerux/client-runtime/environment";
import {
  canCreateProjectInEnvironment,
  getAddProjectInitialQuery,
  getCloneDestinationPath,
  getCloneDirectoryName,
  getCloneDirectoryPath,
} from "@zerux/client-runtime/operations/projects";
import {
  findPromptLinkProjects,
  resolvePromptLinkModelSelection,
} from "@zerux/client-runtime/prompt-links";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@zerux/client-runtime/state/runtime";
import type { EnvironmentProject, EnvironmentThreadShell } from "@zerux/client-runtime/state/shell";
import {
  type NewThreadLink,
  type PromptLinkRepository,
  promptLinkRepositoryName,
} from "@zerux/shared/promptLinks";
import { useAtomValue } from "@effect/atom-react";
import { useLocation } from "@tanstack/react-router";
import { useMessages, T, useGT } from "gt-react";
import { type ReactNode, useEffect, useEffectEvent, useRef, useState } from "react";
import { useComposerDraftStore } from "~/composerDraftStore";
import { isElectron } from "~/env";
import { useNewThreadHandler } from "~/hooks/useHandleNewThread";
import { useScratchProject } from "~/hooks/useScratchProject";
import { readNewThreadProject } from "~/lib/newThreadProject";
import { newProjectId } from "~/lib/utils";
import { readThreadShells, useProjects, waitForProject } from "~/state/entities";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { useEnvironments, usePrimaryEnvironmentId } from "~/state/environments";
import { environmentPresentations } from "~/state/presentation";
import { allReachableShellsLiveAtom } from "~/state/shell";
import { sourceControlEnvironment } from "~/state/sourceControl";
import { useAtomCommand } from "~/state/use-atom-command";
import { sortScopedProjectsForSidebar } from "../Sidebar.logic";
import { Button } from "../ui/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "../ui/empty";
import { SidebarInset } from "../ui/sidebar";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { suggestAppAccessForRemote } from "../sourceControlAppAccessToast";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { placeLinkedPrompt } from "./linkedPrompt";

type LinkState =
  | { readonly status: "opening" }
  | { readonly status: "opened" }
  | { readonly status: "failed"; readonly message: string; readonly title?: string }
  | { readonly status: "missing-repository"; readonly repository: PromptLinkRepository };

type LinkLaunch =
  | { readonly kind: "draft"; readonly project: EnvironmentProject }
  | { readonly kind: "scratch" };

const openedLinkKeys = new Set<string>();

export function NewThreadLinkView({ link }: { readonly link: NewThreadLink }) {
  const m = useMessages();
  const locationKey = useLocation({ select: (location) => location.state.__TSR_key ?? "" });
  const gt = useGT();
  const ready = useAtomValue(allReachableShellsLiveAtom);
  const projects = useProjects();
  const { environments } = useEnvironments();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const handleNewThread = useNewThreadHandler();
  const { scratchEnvironmentId, openScratchProject } = useScratchProject();
  const startProjectClone = useAtomCommand(sourceControlEnvironment.startProjectClone, {
    reportFailure: false,
  });
  const [state, setState] = useState<LinkState>(() =>
    openedLinkKeys.has(locationKey) ? { status: "opened" } : { status: "opening" },
  );
  const [started, setStarted] = useState(false);
  const [launch, setLaunch] = useState<LinkLaunch | null>(null);
  const launchedRef = useRef<LinkLaunch | null>(null);

  const recentProjects = (threads: ReadonlyArray<EnvironmentThreadShell>) =>
    sortScopedProjectsForSidebar(
      projects.filter((project) => project.isScratch !== true),
      threads,
      "updated_at",
    );

  const lastActiveEnvironmentId = () => {
    let latest: EnvironmentThreadShell | undefined;
    for (const thread of readThreadShells()) {
      if (latest === undefined || thread.updatedAt > latest.updatedAt) latest = thread;
    }
    return latest?.environmentId ?? primaryEnvironmentId;
  };

  const openDraft = async (project: EnvironmentProject) => {
    const opened = await handleNewThread(scopeProjectRef(project.environmentId, project.id), {
      replace: true,
    }).catch(() => null);
    if (opened === null) {
      openedLinkKeys.delete(locationKey);
      setState({ status: "failed", message: gt`Zerux could not open a new thread.` });
      return;
    }
    setState({ status: "opened" });
    const notes: Array<string> = [];
    if (link.provider !== null) {
      const providers =
        appAtomRegistry
          .get(environmentPresentations.providersByEnvironmentAtom)
          .get(project.environmentId) ?? [];
      const resolved = resolvePromptLinkModelSelection(providers, {
        provider: link.provider,
        model: link.model,
      });
      if (resolved !== null) {
        useComposerDraftStore.getState().setModelSelection(opened.draftId, resolved.selection, {
          explicit: true,
          replaceOptions: true,
        });
      }
      if (resolved === null || !resolved.exact) {
        notes.push(
          resolved === null
            ? gt`The link asked for ${{ provider: link.provider }}, which is not set up here, so your default model is used.`
            : gt`The link asked for ${{ model: link.model }}, which ${{ provider: link.provider }} does not offer here, so its default model is used.`,
        );
      }
    }
    if (link.prompt === null || link.prompt.text.length === 0) return;
    placeLinkedPrompt(opened.draftId, link.prompt, notes, m);
  };

  const openScratchDraft = async () => {
    const environmentId = scratchEnvironmentId(lastActiveEnvironmentId());
    const project = environmentId === null ? null : await openScratchProject(environmentId);
    if (project === null) {
      openedLinkKeys.delete(locationKey);
      setState({
        status: "failed",
        message: gt`None of your machines can start a thread without a project right now.`,
      });
      return;
    }
    await openDraft(project);
  };

  const openWithoutProject = () => {
    setState({ status: "opening" });
    void openScratchDraft();
  };

  const cloneRepository = async (repository: PromptLinkRepository) => {
    const canClone = (entry: (typeof environments)[number]) =>
      canCreateProjectInEnvironment(entry.connection.phase) &&
      entry.serverConfig?.newProjectsRoot != null;
    const lastActiveId = lastActiveEnvironmentId();
    const lastActive = environments.find((entry) => entry.environmentId === lastActiveId);
    // Without thread history or a local server, the only machine that can clone is the clear choice.
    const cloneable = environments.filter(canClone);
    const environment =
      lastActive !== undefined && canClone(lastActive)
        ? lastActive
        : cloneable.length === 1
          ? cloneable[0]
          : undefined;
    const environmentId = environment?.environmentId ?? null;
    const serverConfig = environment?.serverConfig ?? null;
    const newProjectsRoot = serverConfig?.newProjectsRoot ?? null;
    if (environmentId === null || serverConfig === null || newProjectsRoot === null) {
      setState({
        status: "failed",
        message: gt`This machine cannot clone from a link. Update Zerux on it, or clone the repository from the command palette.`,
      });
      return;
    }
    setState({ status: "opening" });
    const remoteUrl = repository.url;
    const settings = serverConfig.settings;
    const result = await startProjectClone({
      environmentId,
      input: {
        projectId: newProjectId(),
        title: getCloneDirectoryName(remoteUrl),
        createdAt: new Date().toISOString(),
        remoteUrl,
        destinationPath: getCloneDestinationPath(
          settings.ghqCloneLayout
            ? getAddProjectInitialQuery(settings.addProjectBaseDirectory)
            : newProjectsRoot,
          getCloneDirectoryPath(remoteUrl, settings.ghqCloneLayout === true),
        ),
      },
    });
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: gt`Clone failed`,
            description: thrownErrorMessage(error, m) ?? gt`An error occurred.`,
          }),
        );
      }
      setState({ status: "missing-repository", repository });
      return;
    }
    void suggestAppAccessForRemote(environmentId, remoteUrl);
    const project = await waitForProject(
      scopeProjectRef(environmentId, result.value.projectId),
      5_000,
    ).catch(() => null);
    if (project === null) {
      setState({
        status: "failed",
        message: gt`The clone started, but its project did not appear.`,
      });
      return;
    }
    await openDraft(project);
  };

  if (ready && state.status === "opening" && !started) {
    setStarted(true);
    const repository = link.repository;
    const recentProject =
      repository === null
        ? undefined
        : findPromptLinkProjects(recentProjects(readThreadShells()), repository)[0];
    const project = recentProject && readNewThreadProject(recentProject);
    if (repository === null) {
      setLaunch({ kind: "scratch" });
    } else if (project === undefined) {
      setState({ status: "missing-repository", repository });
    } else {
      setLaunch({ kind: "draft", project });
    }
  }

  const runLaunch = useEffectEvent((next: LinkLaunch) => {
    openedLinkKeys.add(locationKey);
    switch (next.kind) {
      case "scratch":
        void openScratchDraft();
        return;
      case "draft":
        void openDraft(next.project);
        return;
    }
  });

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- runs each launch decision once: opens a draft
  useEffect(() => {
    if (launch === null || launchedRef.current === launch) return;
    launchedRef.current = launch;
    runLaunch(launch);
  }, [launch]);

  switch (state.status) {
    case "opening":
      return <LinkPage title={gt`Opening the link...`} />;
    case "opened":
      return (
        <LinkPage title={gt`This link is open`}>
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              openedLinkKeys.delete(locationKey);
              setStarted(false);
              setState({ status: "opening" });
            }}
          >
            <T>Open it again</T>
          </Button>
        </LinkPage>
      );
    case "failed":
      return (
        <LinkPage title={state.title ?? gt`Could not open the link`} description={state.message} />
      );
    case "missing-repository": {
      const name = promptLinkRepositoryName(state.repository);
      return (
        <LinkPage
          title={gt`You don't have ${{ repository: name }}`}
          description={gt`Clone it to work on it here, or start without a project.`}
        >
          <Button size="sm" onClick={() => void cloneRepository(state.repository)}>
            {gt`Clone ${{ repository: name }}`}
          </Button>
          <Button size="sm" variant="outline" onClick={openWithoutProject}>
            <T>Use without project</T>
          </Button>
        </LinkPage>
      );
    }
  }
}

function LinkPage({
  title,
  description,
  children,
}: {
  readonly title: string;
  readonly description?: string;
  readonly children?: ReactNode;
}) {
  return (
    <SidebarInset className="h-dvh min-h-0 overflow-hidden overscroll-y-none">
      {isElectron ? <WorkspacePageHeader electron /> : null}
      <Empty className="flex-1">
        <EmptyHeader className="max-w-md">
          <EmptyTitle>{title}</EmptyTitle>
          {description ? <EmptyDescription>{description}</EmptyDescription> : null}
          {children ? <div className="mt-5 flex justify-center gap-2">{children}</div> : null}
        </EmptyHeader>
      </Empty>
    </SidebarInset>
  );
}
