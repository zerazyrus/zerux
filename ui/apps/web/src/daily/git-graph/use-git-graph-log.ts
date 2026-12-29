import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { callDaily, failureText } from "../call";
import {
  GIT_GRAPH_PAGE_SIZE,
  type GitGraphLogResult,
  type GitGraphRepoSettings,
} from "./git-graph-types";

export type GitGraphLogState =
  | { status: "loading"; result?: GitGraphLogResult | undefined }
  | { status: "ready"; result: GitGraphLogResult }
  | { status: "error"; error: string; result?: GitGraphLogResult | undefined };

/** Loads the graph of one checkout once its settings are known; an answer a later question overtook is dropped. */
export function useGitGraphLog({
  environmentId,
  cwd,
  visible,
  selectedRefs,
  showRemoteBranches,
  settings,
  statusKey,
}: {
  environmentId: EnvironmentId;
  cwd: string;
  visible: boolean;
  selectedRefs: string[] | null;
  showRemoteBranches: boolean;
  settings: GitGraphRepoSettings | null;
  /** Changes with the checkout, which another program may have changed. */
  statusKey: string;
}): {
  state: GitGraphLogState;
  refresh: () => Promise<void>;
  loadMore: () => void;
} {
  const [state, setState] = useState<GitGraphLogState>({ status: "loading" });
  const [limit, setLimit] = useState(GIT_GRAPH_PAGE_SIZE);
  const asked = useRef(0);

  const request = settings && {
    worktreePath: cwd,
    refs: selectedRefs,
    showRemoteBranches,
    limit,
    options: {
      showStashes: settings.showStashes,
      showTags: settings.showTags,
      includeReflogs: settings.includeReflogs,
      firstParentOnly: settings.firstParentOnly,
      hiddenRemotes: settings.hiddenRemotes,
    },
  };
  const requestKey = JSON.stringify(request);

  const refresh = async () => {
    if (!request) return;
    const id = ++asked.current;
    setState((previous) => ({ status: "loading", result: previous.result }));
    try {
      const result = await callDaily<GitGraphLogResult>(environmentId, "gitGraph", "log", request);
      if (asked.current === id) setState({ status: "ready", result });
    } catch (error) {
      if (asked.current === id) {
        setState((previous) => ({
          status: "error",
          error: failureText(error),
          result: previous.result,
        }));
      }
    }
  };

  const read = useEffectEvent(refresh);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the graph from the server when what it shows or the checkout changed
  useEffect(() => {
    if (visible) void read();
  }, [environmentId, requestKey, statusKey, visible]);

  return { state, refresh, loadMore: () => setLimit((current) => current + GIT_GRAPH_PAGE_SIZE) };
}
