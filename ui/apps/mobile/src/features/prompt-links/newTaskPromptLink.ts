import { errorDisplayMessage } from "@zerux/client-runtime/errors";
import * as Dialog from "../../components/ui/Dialog";
import {
  StackActions,
  type NavigationState,
  type PartialState,
  type StackActionType,
} from "@react-navigation/native";
import {
  availableScratchWorkspaceRoot,
  getCloneDirectoryName,
} from "@zerux/client-runtime/operations/projects";
import {
  findPromptLinkProjects,
  parseNewThreadLink,
  resolvePromptLinkModelSelection,
} from "@zerux/client-runtime/prompt-links";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@zerux/client-runtime/state/runtime";
import type { EnvironmentProject } from "@zerux/client-runtime/state/shell";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import {
  type LinkedPrompt,
  type PromptLinkRepository,
  promptLinkRepositoryName,
} from "@zerux/shared/promptLinks";
import * as Atom from "effect/reactivity/Atom";
import { getMessages, msg, type M } from "gt-react-native";

import { findLinkedRoute, findStackRoute, updateLinkedRoute } from "../../lib/appLinking";
import { rootNavigationRef } from "../../lib/rootNavigation";
import { appAtomRegistry } from "../../state/atom-registry";
import { readNewThreadProject } from "../../state/new-thread-project";
import { environmentProjects, projectEnvironment } from "../../state/projects";
import { environmentServerConfigsAtom } from "../../state/server";
import { environmentThreadShells } from "../../state/threads";
import {
  createNewTaskDraft,
  setComposerDraftText,
  updateComposerDraftSettings,
  waitForComposerDraftsLoaded,
} from "../../state/use-composer-drafts";
import { workspaceConnections, workspaceStateAtom } from "../../state/workspace";
import { showPromptLinkNotice } from "./prompt-link-actions";
import {
  latestThreadEnvironmentIds,
  promptLinkNotice,
  promptLinkScratchEnvironmentId,
  promptLinkSearchFromParams,
  stepPendingPromptLink,
  withoutPromptLinkParams,
} from "./prompt-link-model";

// Found at any depth, both in the parsed link and on the live stack, so the two never disagree on
// whether the link has landed.
const NEW_TASK_ROUTE = "NewTaskProject";
const NEW_TASK_ROUTES = [NEW_TASK_ROUTE];

type LinkedDraftRequest = {
  readonly prompt: LinkedPrompt | null;
  readonly provider: string | null;
  readonly model: string | null;
};

// A cold launch from a link has no projects or threads yet. Matching then would offer to clone a
// repository the user already has.
const shellsSettledAtom = Atom.make((get) => {
  const workspace = get(workspaceStateAtom);
  return !(
    workspace.isLoadingConnections ||
    workspace.hasPendingShellSnapshot ||
    // A machine still connecting may hold the repository. One that keeps failing to reconnect has
    // settled offline, and must not hold every link.
    workspace.connectingEnvironments.some(
      (environment) =>
        environment.connectionState === "connecting" || environment.connectionError === null,
    )
  );
}).pipe(Atom.withLabel("mobile:prompt-link-shells-settled"));

let pendingLink: string | null = null;
let stopWaitingForShells: (() => void) | null = null;

/**
 * `new?prompt=…&repo=…` drops its params as it arrives, so the screen never sees them and each
 * opening resolves once. It resolves when its screen is on the navigation state that follows and
 * the shells have settled; a newer link replaces one still waiting.
 */
export function takeNewTaskPromptLink(
  state: PartialState<NavigationState> | undefined,
): PartialState<NavigationState> | undefined {
  const route = findLinkedRoute(state, NEW_TASK_ROUTES);
  const search = promptLinkSearchFromParams(
    route?.params as Readonly<Record<string, unknown>> | undefined,
  );
  if (search === null) return state;
  pendingLink = search;
  return updateLinkedRoute(state, NEW_TASK_ROUTES, (linked) => ({
    ...linked,
    params: withoutPromptLinkParams(linked.params),
  }));
}

/** Wired to the navigation container's state changes. */
export function resolvePendingNewTaskPromptLink(state: NavigationState | undefined): void {
  if (pendingLink === null) return;
  const step = stepPendingPromptLink(pendingLink, {
    // A screen pushed above New task (such as Add project) drops the link, so it never lands
    // over the wrong screen.
    screenOnStack: findStackRoute(state, NEW_TASK_ROUTE)?.focused === true,
    ready: appAtomRegistry.get(shellsSettledAtom),
  });
  if (step.pending === null) dropPendingLink();
  else pendingLink = step.pending;
  if (step.resolve !== null) void resolveLink(step.resolve);
  else if (step.pending !== null) {
    stopWaitingForShells ??= appAtomRegistry.subscribe(shellsSettledAtom, (settled) => {
      if (settled) resolvePendingNewTaskPromptLink(rootNavigationRef.getRootState());
    });
  }
}

function dropPendingLink(): void {
  pendingLink = null;
  stopWaitingForShells?.();
  stopWaitingForShells = null;
}

/** Dispatches as the new-task screen would, so `replace` swaps that screen out. */
function dispatchFromNewTask(action: StackActionType): void {
  const root = rootNavigationRef.getRootState();
  const screen = findStackRoute(root, NEW_TASK_ROUTE);
  const target = screen?.navigatorKey ?? root?.key;
  rootNavigationRef.dispatch({
    ...action,
    ...(target ? { target } : {}),
    ...(screen ? { source: screen.routeKey } : {}),
  });
}

function writeDraft(
  draftKey: string,
  environmentId: EnvironmentId,
  request: LinkedDraftRequest,
): boolean {
  if (request.prompt) setComposerDraftText(draftKey, request.prompt.text);
  if (request.provider === null) return false;
  const resolved = resolvePromptLinkModelSelection(
    appAtomRegistry.get(environmentServerConfigsAtom).get(environmentId)?.providers ?? [],
    { provider: request.provider, model: request.model },
  );
  if (resolved) updateComposerDraftSettings(draftKey, { modelSelection: resolved.selection });
  return resolved?.exact !== true;
}

async function openProjectDraft(project: EnvironmentProject, request: LinkedDraftRequest) {
  const m = await getMessages();
  try {
    await waitForComposerDraftsLoaded();
  } catch {
    Dialog.alert(
      m(msg("Could not open link")),
      m(msg("Drafts could not be loaded, so the prompt was not added.")),
    );
    return;
  }
  const draftKey = createNewTaskDraft({
    environmentId: project.environmentId,
    projectId: project.id,
  });
  const modelUnavailable = writeDraft(draftKey, project.environmentId, request);
  dispatchFromNewTask(
    StackActions.push("Thread", {
      draft: {
        draftId: draftKey,
        title: project.title,
      },
    }),
  );
  if (request.prompt || modelUnavailable) {
    showPromptLinkNotice(
      m,
      promptLinkNotice(
        {
          hiddenCharacters: request.prompt?.hiddenCharacters ?? 0,
          modelUnavailable,
        },
        m,
      ),
    );
  }
}

async function openScratchDraft(request: LinkedDraftRequest) {
  const m = await getMessages();
  const serverConfigs = appAtomRegistry.get(environmentServerConfigsAtom);
  const environmentId = promptLinkScratchEnvironmentId(
    latestThreadEnvironmentIds(appAtomRegistry.get(environmentThreadShells.threadShellsAtom)),
    appAtomRegistry
      .get(workspaceConnections.environmentsAtom)
      .filter(
        (environment) =>
          availableScratchWorkspaceRoot(
            environment.connectionState,
            serverConfigs.get(environment.environmentId),
          ) !== null,
      )
      .map((environment) => environment.environmentId),
  );
  if (environmentId === null) {
    Dialog.alert(
      m(msg("Could not start without a project")),
      m(msg("No connected environment offers threads without a project.")),
    );
    return;
  }
  const result = await runAtomCommand(
    appAtomRegistry,
    projectEnvironment.openScratch,
    { environmentId, input: {} },
    { reportFailure: false },
  );
  if (result._tag === "Failure") {
    if (!isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      Dialog.alert(
        m(msg("Could not start without a project")),
        error instanceof Error
          ? (errorDisplayMessage(error, m) ?? error.message)
          : m(msg("The folder for threads without a project could not be created.")),
      );
    }
    return;
  }
  await openProjectDraft(result.value, request);
}

function cloneRepository(repository: PromptLinkRepository, request: LinkedDraftRequest, m: M) {
  // The clone screen lets the user pick another environment before cloning.
  const environmentId =
    appAtomRegistry.get(environmentProjects.projectsAtom)[0]?.environmentId ??
    appAtomRegistry.get(workspaceConnections.environmentsAtom)[0]?.environmentId ??
    null;
  if (environmentId === null) {
    Dialog.alert(m(msg("Could not clone")), m(msg("Connect an environment first.")));
    return;
  }
  const prompt = appAtomRegistry.get(environmentServerConfigsAtom).has(environmentId)
    ? request.prompt
    : null;
  dispatchFromNewTask(
    StackActions.push("AddProjectDestination", {
      environmentId,
      remoteUrl: repository.url,
      repositoryTitle: promptLinkRepositoryName(repository),
      repositoryName: getCloneDirectoryName(repository.url),
      ...(prompt ? { prompt: prompt.text } : {}),
    }),
  );
  if (!request.prompt) return;
  showPromptLinkNotice(
    m,
    [
      promptLinkNotice(
        {
          hiddenCharacters: request.prompt.hiddenCharacters,
          modelUnavailable: prompt !== null && request.provider !== null,
        },
        m,
      ),
      prompt
        ? m(msg("The prompt opens in a new task once the clone starts."))
        : m(msg("Open the link again after the clone to get the prompt.")),
    ].join("\n\n"),
  );
}

async function resolveLink(linkSearch: string) {
  const m = await getMessages();
  if (
    pendingLink !== null ||
    !findStackRoute(rootNavigationRef.getRootState(), NEW_TASK_ROUTE)?.focused
  )
    return;
  const parsed = parseNewThreadLink(linkSearch, m);
  if (!parsed.ok) {
    Dialog.alert(m(msg("Could not open link")), parsed.error);
    return;
  }
  const { repository, ...request } = parsed.value;
  if (repository === null) {
    void openScratchDraft(request);
    return;
  }
  const lastActivity = new Map<string, string>();
  for (const thread of appAtomRegistry.get(environmentThreadShells.threadShellsAtom)) {
    const key = `${thread.environmentId}:${thread.projectId}`;
    if (thread.updatedAt > (lastActivity.get(key) ?? "")) lastActivity.set(key, thread.updatedAt);
  }
  const activityOf = (project: EnvironmentProject) =>
    lastActivity.get(`${project.environmentId}:${project.id}`) ?? "";
  const projects = findPromptLinkProjects(
    [...appAtomRegistry.get(environmentProjects.projectsAtom)].sort((left, right) =>
      activityOf(right).localeCompare(activityOf(left)),
    ),
    repository,
  );
  const project = projects[0] && readNewThreadProject(projects[0]);
  if (project) {
    void openProjectDraft(project, request);
    return;
  }
  Dialog.alert(
    m(msg`You don't have ${{ repository: promptLinkRepositoryName(repository) }}`),
    undefined,
    [
      { text: m(msg("Cancel")), style: "cancel" },
      ...(request.prompt
        ? [{ text: m(msg("Use without project")), onPress: () => void openScratchDraft(request) }]
        : []),
      {
        text: m(msg({ context: "verb, clones the repository" })`Clone`),
        onPress: () => cloneRepository(repository, request, m),
      },
    ],
  );
}
