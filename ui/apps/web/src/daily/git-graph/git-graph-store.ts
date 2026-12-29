import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useEffect, useEffectEvent, useState } from "react";
import { create } from "zustand";

import { callDaily, failureText } from "../call";
import type { GitGraphRepoSettings } from "./git-graph-types";

/** What a Git Graph tab shows; kept outside the tab so switching tabs does not lose it. */
export type GitGraphViewState = {
  /** Full ref names; null shows every branch. */
  selectedRefs: string[] | null;
  expandedId: string | null;
};

const EMPTY_VIEW: GitGraphViewState = { selectedRefs: null, expandedId: null };

type GitGraphStore = {
  showRemoteBranches: boolean;
  viewByCheckout: Record<string, GitGraphViewState>;
  settingsByRepo: Record<string, GitGraphRepoSettings>;
  setShowRemoteBranches: (show: boolean) => void;
  patchView: (checkoutKey: string, patch: Partial<GitGraphViewState>) => void;
  loadRepoSettings: (environmentId: EnvironmentId, repoId: string) => Promise<void>;
  saveRepoSettings: (
    environmentId: EnvironmentId,
    repoId: string,
    settings: GitGraphRepoSettings,
  ) => Promise<void>;
};

export const useGitGraphStore = create<GitGraphStore>()((set, get) => {
  const keep = (key: string, settings: GitGraphRepoSettings) =>
    set((s) => ({ settingsByRepo: { ...s.settingsByRepo, [key]: settings } }));
  return {
    showRemoteBranches: true,
    viewByCheckout: {},
    settingsByRepo: {},
    setShowRemoteBranches: (showRemoteBranches) => set({ showRemoteBranches }),
    patchView: (checkoutKey, patch) =>
      set((s) => ({
        viewByCheckout: {
          ...s.viewByCheckout,
          [checkoutKey]: { ...(s.viewByCheckout[checkoutKey] ?? EMPTY_VIEW), ...patch },
        },
      })),
    loadRepoSettings: async (environmentId, repoId) => {
      const key = `${environmentId}:${repoId}`;
      if (get().settingsByRepo[key]) return;
      keep(
        key,
        await callDaily<GitGraphRepoSettings>(environmentId, "gitGraph", "getSettings", repoId),
      );
    },
    saveRepoSettings: async (environmentId, repoId, settings) => {
      await callDaily(environmentId, "gitGraph", "setSettings", repoId, settings);
      keep(`${environmentId}:${repoId}`, settings);
    },
  };
});

export function useGitGraphViewState(checkoutKey: string): GitGraphViewState {
  return useGitGraphStore((s) => s.viewByCheckout[checkoutKey] ?? EMPTY_VIEW);
}

/** Null until this repo's settings arrive; a newly seen checkout then starts on the initial branches. */
export function useGitGraphRepoSettings(
  environmentId: EnvironmentId,
  repoId: string,
  checkoutKey: string,
): { settings: GitGraphRepoSettings | null; error: string | null; retry: () => void } {
  const settings = useGitGraphStore((s) => s.settingsByRepo[`${environmentId}:${repoId}`] ?? null);
  const [error, setError] = useState<string | null>(null);
  const load = () => {
    useGitGraphStore
      .getState()
      .loadRepoSettings(environmentId, repoId)
      .then(
        () => setError(null),
        (cause: unknown) => setError(failureText(cause)),
      );
  };
  const read = useEffectEvent(load);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the repository's settings from the server
  useEffect(() => {
    read();
  }, [environmentId, repoId]);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- a checkout seen for the first time starts on the saved branches once they arrive
  useEffect(() => {
    const store = useGitGraphStore.getState();
    if (settings && !store.viewByCheckout[checkoutKey]) {
      store.patchView(checkoutKey, { selectedRefs: settings.initialBranches });
    }
  }, [settings, checkoutKey]);
  return { settings, error: settings ? null : error, retry: load };
}
