import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useEffect } from "react";
import { create } from "zustand";

import { useComposerDraftStore } from "~/composerDraftStore";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { readProjects, readThreadShells } from "~/state/entities";
import { serverEnvironment } from "~/state/server";
import { callDaily, failureText } from "../call";
import type { SftpConfigState } from "./sftp-types";

export interface SftpWorkspace {
  readonly environmentId: EnvironmentId;
  /** The folder whose files are transferred: a worktree, or the project itself. */
  readonly workspacePath: string;
  /** The project's folder, which all its worktrees share connections through. */
  readonly projectPath: string;
}

const environmentPrefix = (environmentId: EnvironmentId) => `${environmentId}\0`;

export const sftpKey = ({ environmentId, workspacePath, projectPath }: SftpWorkspace) =>
  `${environmentPrefix(environmentId)}${projectPath}\0${workspacePath}`;

export function callSftp<Result>(
  { environmentId, workspacePath, projectPath }: SftpWorkspace,
  action: string,
  request?: object,
): Promise<Result> {
  return callDaily<Result>(environmentId, "sftp", action, {
    workspacePath,
    projectPath,
    ...request,
  });
}

interface SftpStore {
  /** Keyed by `sftpKey`. */
  states: Readonly<Record<string, SftpConfigState | undefined>>;
  /** Bumped when a workspace's connections change, so an open remote tree reloads. */
  revisions: Readonly<Record<string, number>>;
  load: (workspace: SftpWorkspace) => Promise<SftpConfigState>;
  /** Stores the state that a change of the connections left. */
  apply: (workspace: SftpWorkspace, state: SftpConfigState) => void;
}

const loading = new Map<string, Promise<SftpConfigState>>();

export const useSftpStore = create<SftpStore>()((set, get) => ({
  states: {},
  revisions: {},
  load: (workspace) => {
    const key = sftpKey(workspace);
    const before = get().states[key];
    const read = async () => {
      let state: SftpConfigState;
      try {
        state = await callSftp<SftpConfigState>(workspace, "getState");
      } catch (error) {
        state = { status: "invalid", error: failureText(error) };
      }
      if (loading.get(key) === pending) loading.delete(key);
      // A change that finished meanwhile is newer than what this read.
      const current = get().states[key];
      if (current !== undefined && current !== before) return current;
      set(({ states }) => ({ states: { ...states, [key]: state } }));
      return state;
    };
    const pending = read();
    loading.set(key, pending);
    return pending;
  },
  apply: (workspace, state) => {
    const key = sftpKey(workspace);
    const prefix = environmentPrefix(workspace.environmentId);
    set(({ states, revisions }) => ({
      // Other worktrees share these connections, and an import reaches other projects.
      states: {
        ...Object.fromEntries(
          Object.entries(states).filter(([other]) => !other.startsWith(prefix)),
        ),
        [key]: state,
      },
      revisions: { ...revisions, [key]: (revisions[key] ?? 0) + 1 },
    }));
  },
}));

/** Reads the connections again after an import. */
export async function reloadSftpState(workspace: SftpWorkspace): Promise<void> {
  useSftpStore.getState().apply(workspace, await callSftp<SftpConfigState>(workspace, "getState"));
}

/** The workspace's connections, read from the server once. */
export function ensureSftpState(workspace: SftpWorkspace): Promise<SftpConfigState> {
  const key = sftpKey(workspace);
  const { states, load } = useSftpStore.getState();
  const known = states[key];
  if (known !== undefined && known.status !== "invalid") return Promise.resolve(known);
  return loading.get(key) ?? load(workspace);
}

/** The workspace's connections, read again whenever a panel opens. */
export function useSftpState(workspace: SftpWorkspace): SftpConfigState | undefined {
  const { environmentId, workspacePath, projectPath } = workspace;
  const state = useSftpStore((store) => store.states[sftpKey(workspace)]);
  const known = state !== undefined;
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the connections from the server, which does not announce changes made elsewhere
  useEffect(() => {
    void useSftpStore.getState().load({ environmentId, workspacePath, projectPath });
  }, [environmentId, workspacePath, projectPath]);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the connections again once a change in another worktree dropped them
  useEffect(() => {
    if (!known) void ensureSftpState({ environmentId, workspacePath, projectPath });
  }, [known, environmentId, workspacePath, projectPath]);
  return state;
}

/** The SFTP workspace of a folder: a project's own or one of its worktrees. */
export function findSftpWorkspace(environmentId: EnvironmentId, cwd: string): SftpWorkspace | null {
  const config = appAtomRegistry.get(serverEnvironment.configValueAtom(environmentId));
  if (config?.dailyTools !== true) return null;
  const projects = readProjects().filter((project) => project.environmentId === environmentId);
  const inWorktree = (thread: { environmentId: EnvironmentId; worktreePath: string | null }) =>
    thread.environmentId === environmentId && thread.worktreePath === cwd;
  const projectOfWorktree = () => {
    const thread =
      readThreadShells().find(inWorktree) ??
      Object.values(useComposerDraftStore.getState().draftThreadsByThreadKey).find(inWorktree);
    return projects.find((project) => project.id === thread?.projectId);
  };
  const project =
    projects.find(({ workspaceRoot }) => workspaceRoot === cwd) ?? projectOfWorktree();
  return project ? { environmentId, workspacePath: cwd, projectPath: project.workspaceRoot } : null;
}
