import { RegistryContext } from "@effect/atom-react";
import { scopeProjectRef } from "@zerux/client-runtime/environment";
import {
  AuthSourceControlWriteScope,
  EnvironmentId,
  ProjectId,
  ThreadId,
  type AuthSessionState,
  type ScopedThreadRef,
  type VcsRef,
} from "@zerux/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

const SCRATCH_ROOT = "/home/user/.zerux/scratch";

const state = vi.hoisted(() => ({
  workspaceRoot: "",
  folder: "",
  configLoaded: true,
  configAtom: null as unknown,
  hasServerThread: true,
  statusAtom: null as unknown,
  refsAtom: null as unknown,
}));

// The read of zerux.json is a cache: a re-read is the only way to see what is on disk now.
const zeruxFile = vi.hoisted(() => ({
  disk: "",
  cached: "",
  listeners: new Set<() => void>(),
}));

vi.mock(import("~/components/files/projectFilesQueryState"), async (importOriginal) => {
  const actual = await importOriginal();
  const { useSyncExternalStore } = await import("react");
  return {
    ...actual,
    useProjectFileQuery: ((_environmentId: unknown, _cwd: string, relativePath: string | null) => {
      const contents = useSyncExternalStore(
        (listener) => {
          zeruxFile.listeners.add(listener);
          return () => zeruxFile.listeners.delete(listener);
        },
        () => zeruxFile.cached,
      );
      const refresh = () => {
        zeruxFile.cached = zeruxFile.disk;
        for (const listener of zeruxFile.listeners) listener();
      };
      const data =
        relativePath === "zerux.json" && contents !== ""
          ? { relativePath, contents, byteLength: contents.length, truncated: false }
          : null;
      return {
        data,
        error: null,
        isPending: false,
        readError: null,
        isNotFile: false,
        isFile: data !== null,
        refresh,
      };
    }) as never,
  };
});

vi.mock(import("~/state/entities"), async (importOriginal) => {
  const threadShell = (ref: unknown) =>
    ref === null || !state.hasServerThread
      ? null
      : {
          id: "thread",
          environmentId: "environment",
          projectId: "project",
          worktreePath: state.folder,
          branch: null,
          runtime: null,
        };
  return {
    ...(await importOriginal()),
    useProject: ((ref: unknown) =>
      ref === null
        ? null
        : {
            id: "project",
            environmentId: "environment",
            title: state.workspaceRoot === SCRATCH_ROOT ? "No project" : "plain",
            workspaceRoot: state.workspaceRoot,
            scripts: [],
          }) as never,
    useProjects: (() => []) as never,
    useQuietThreadShell: threadShell as never,
    readThreadShell: threadShell as never,
    useServerConfigs: (() =>
      new Map(
        state.configLoaded
          ? [
              [
                EnvironmentId.make("environment"),
                {
                  scratchWorkspaceRoot: SCRATCH_ROOT,
                  environment: { capabilities: {} },
                },
              ],
            ]
          : [],
      )) as never,
    useServerConfigEnvironmentIds: () =>
      new Set(state.configLoaded ? [EnvironmentId.make("environment")] : []),
  };
});
vi.mock(import("~/state/server"), async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
    serverEnvironment: {
      ...actual.serverEnvironment,
      configValueAtom: (() => state.configAtom) as never,
    },
  };
});
vi.mock(import("~/state/session"), async (importOriginal) => {
  const actual = await importOriginal();
  const session = Atom.make(
    AsyncResult.success({
      authenticated: true,
      scopes: [AuthSourceControlWriteScope],
      auth: {
        policy: "remote-reachable",
        bootstrapMethods: ["one-time-token"],
        sessionMethods: ["bearer-access-token"],
        sessionCookieName: "zerux_session",
      },
    } as const satisfies AuthSessionState),
  );
  return {
    ...actual,
    environmentSession: {
      ...actual.environmentSession,
      sessionStateAtom: (() => session) as never,
    },
  };
});
// Neither folder is a repository by default, which is what the server reports for both.
vi.mock(import("~/state/vcs"), async (importOriginal) => {
  const actual = await importOriginal();
  const notARepo = Atom.make(
    AsyncResult.success({
      isRepo: false,
      hasPrimaryRemote: false,
      isDefaultRef: false,
      refName: null,
      hasWorkingTreeChanges: false,
      workingTree: { files: [], insertions: 0, deletions: 0 },
      hasUpstream: false,
      aheadCount: 0,
      behindCount: 0,
      aheadOfDefaultCount: 0,
      pr: null,
    }),
  );
  return {
    ...actual,
    vcsEnvironment: {
      ...actual.vcsEnvironment,
      status: (() => state.statusAtom ?? notARepo) as never,
      listRefs: (() => state.refsAtom) as never,
      refreshLocalStatusForPicker: {
        ...actual.vcsEnvironment.refreshLocalStatusForPicker,
        run: () => Effect.void,
      } as never,
      switchRef: {
        ...actual.vcsEnvironment.switchRef,
        run: (_registry: unknown, target: { input: { refName: string } }) =>
          Effect.succeed({ refName: target.input.refName }),
      } as never,
    },
  };
});

import { render } from "../../../test/render";
import { DraftId, useComposerDraftStore } from "../../composerDraftStore";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { useRightPanelStore } from "../../rightPanelStore";
import { PopoverCreateHandle } from "../ui/popover";
import { ChatCanvasContext } from "./ChatCanvasContext";
import { resolveChatCanvasLayout } from "./chatCanvasLayout";
import { ThreadDetailsPanel } from "./ThreadDetailsPanel";

const threadRef: ScopedThreadRef = {
  environmentId: EnvironmentId.make("environment"),
  threadId: ThreadId.make("thread"),
};
const container = { width: 1200, height: 800 };
const placement = { x: 908, y: 0, right: 12, width: 280, height: 400 } as const;

function setup(input: {
  workspaceRoot: string;
  folder: string;
  configLoaded?: boolean;
  hasServerThread?: boolean;
  repo?: { currentBranch: string; refs: readonly VcsRef[] };
  workingTree?: { insertions: number; deletions: number };
  draftId?: DraftId;
}) {
  state.configLoaded = input.configLoaded ?? true;
  if (state.configAtom === null) {
    state.configAtom = Atom.make<unknown>(undefined);
  }
  appAtomRegistry.set(
    state.configAtom as Atom.Writable<unknown>,
    state.configLoaded
      ? {
          scratchWorkspaceRoot: SCRATCH_ROOT,
          environment: { capabilities: {} },
          settings: {},
        }
      : undefined,
  );
  state.workspaceRoot = input.workspaceRoot;
  state.folder = input.folder;
  state.hasServerThread = input.hasServerThread ?? true;
  state.statusAtom = input.repo
    ? Atom.make(
        AsyncResult.success({
          isRepo: true,
          hasPrimaryRemote: true,
          isDefaultRef: false,
          refName: input.repo.currentBranch,
          hasWorkingTreeChanges: input.workingTree !== undefined,
          workingTree: {
            rootPath: input.workspaceRoot,
            files: [],
            insertions: input.workingTree?.insertions ?? 0,
            deletions: input.workingTree?.deletions ?? 0,
          },
          hasUpstream: false,
          aheadCount: 0,
          behindCount: 0,
          aheadOfDefaultCount: 0,
          pr: null,
        }),
      )
    : null;
  state.refsAtom = input.repo
    ? Atom.make(
        AsyncResult.success({
          refs: input.repo.refs,
          isRepo: true,
          hasPrimaryRemote: true,
          nextCursor: null,
          totalCount: input.repo.refs.length,
        }),
      )
    : null;
  useRightPanelStore.setState({ threadPanelVisibilityByThreadKey: {} });
  const anchor = document.createElement("div");
  document.body.append(anchor);
  return {
    anchor: { current: anchor },
    handle: PopoverCreateHandle(),
    [Symbol.dispose]: () => {
      if (input.draftId) useComposerDraftStore.getState().clearDraftThread(input.draftId);
      anchor.remove();
    },
  };
}

const machines = (["This Mac", "Server"] as const).map((label, index) => ({
  environmentId: EnvironmentId.make(index === 0 ? "environment" : "other"),
  projectId: ProjectId.make("project"),
  label,
  isPrimary: index === 0,
  machine: "server" as const,
}));

function Panel({
  fixture,
  draftId,
  draftEnvMode,
  worktreePath,
  isGitRepo = false,
  offersWorkspaceModes = false,
  forceNewWorktree = false,
  onMachines = false,
  withScripts = false,
}: {
  fixture: ReturnType<typeof setup>;
  draftId?: DraftId;
  /** Renders an unsent draft in this mode instead of a started thread. */
  draftEnvMode?: "local" | "worktree";
  worktreePath?: string | null;
  isGitRepo?: boolean;
  offersWorkspaceModes?: boolean;
  forceNewWorktree?: boolean;
  onMachines?: boolean;
  withScripts?: boolean;
}) {
  const noop = () => {};
  const scriptResult = async () => ({ ok: true }) as never;
  return (
    <RegistryContext.Provider value={appAtomRegistry}>
      <ChatCanvasContext
        value={{
          container,
          lane: { padding: 48, minChatWidth: 640 },
          layout: resolveChatCanvasLayout({ container, preview: null }),
          previewKey: null,
          measureDetailsCard: noop,
          detailsCardTopInset: 0,
          preferredDetailsCard: placement,
          detailsCardPlacement: placement,
        }}
      >
        <ThreadDetailsPanel
          anchor={fixture.anchor}
          handle={fixture.handle}
          environmentId={threadRef.environmentId}
          threadId={threadRef.threadId}
          projectId={ProjectId.make("project")}
          {...(draftId ? { draftId } : {})}
          worktreePath={
            worktreePath !== undefined
              ? worktreePath
              : draftEnvMode === undefined
                ? state.folder
                : null
          }
          isServerThread={draftEnvMode === undefined}
          activeProjectName={state.workspaceRoot === SCRATCH_ROOT ? "No project" : "plain"}
          activeProjectScripts={withScripts ? [] : undefined}
          preferredScriptId={null}
          keybindings={[]}
          availableEditors={[]}
          showOpenInPicker={false}
          openInShortcutEnabled={false}
          gitCwd={state.folder}
          workspaceMutationId={null}
          isGitRepo={isGitRepo}
          offersWorkspaceModes={offersWorkspaceModes}
          forceNewWorktree={forceNewWorktree}
          envLocked={draftEnvMode === undefined}
          availableEnvironments={onMachines ? machines : []}
          {...(onMachines ? { onEnvironmentChange: noop } : {})}
          onEnvModeChange={noop}
          envMode={draftEnvMode ?? "local"}
          startFromOrigin={false}
          onStartFromOriginChange={noop}
          onComposerFocusRequest={noop}
          onRunProjectScript={noop}
          onAddProjectScript={scriptResult}
          onUpdateProjectScript={scriptResult}
          onDeleteProjectScript={scriptResult}
          usage={{} as never}
          taskList={null}
        />
      </ChatCanvasContext>
    </RegistryContext.Provider>
  );
}

it("updates the draft base branch instead of checking out a previous worktree when forceNewWorktree is set", async () => {
  const worktreePath = "/work/repo/.zerux/worktrees/prev";
  const draftId = DraftId.make("multi-model-draft");
  using fixture = setup({
    workspaceRoot: "/work/repo",
    folder: worktreePath,
    hasServerThread: false,
    repo: {
      currentBranch: "zerux/previous",
      refs: [
        { name: "zerux/previous", current: true, isDefault: false, worktreePath },
        { name: "feature", current: false, isDefault: false, worktreePath: null },
        { name: "main", current: false, isDefault: true, worktreePath: "/work/repo" },
      ],
    },
    draftId,
  });
  const store = useComposerDraftStore.getState();
  store.setProjectDraftThreadId(
    scopeProjectRef(threadRef.environmentId, ProjectId.make("project")),
    draftId,
  );
  store.setDraftThreadContext(draftId, {
    branch: "zerux/previous",
    worktreePath,
    envMode: "worktree",
  });

  await using _screen = await render(
    <Panel
      fixture={fixture}
      draftId={draftId}
      draftEnvMode="worktree"
      worktreePath={worktreePath}
      isGitRepo
      offersWorkspaceModes
      forceNewWorktree
    />,
  );

  const branchTrigger = page.getByRole("combobox", { name: /^Branch:/ });
  await expect.element(branchTrigger).toHaveAccessibleName("Branch: From zerux/previous");
  await branchTrigger.click();
  await page.getByRole("option", { name: "feature", exact: true }).click();

  await expect.element(branchTrigger).toHaveAccessibleName("Branch: From feature");
  expect(useComposerDraftStore.getState().getDraftSession(draftId)).toMatchObject({
    branch: "feature",
    worktreePath: null,
    envMode: "worktree",
  });
});

it("names the Changes row's line counts in words for screen readers", async () => {
  using fixture = setup({
    workspaceRoot: "/work/repo",
    folder: "/work/repo",
    repo: {
      currentBranch: "feature",
      refs: [{ name: "feature", current: true, isDefault: false, worktreePath: "/work/repo" }],
    },
    workingTree: { insertions: 84, deletions: 2 },
  });

  await using _screen = await render(<Panel fixture={fixture} isGitRepo />);

  const changes = page.getByRole("button", { name: /^Changes/ });
  await expect.element(changes).toHaveAccessibleName(/84 additions, 2 deletions/);
});
