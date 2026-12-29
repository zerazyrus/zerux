import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { VcsStatusResult } from "@zerux/contracts/git";
import * as AsyncResult from "effect/reactivity/AsyncResult";

import { useEnvironmentQuerySelector } from "~/state/query";
import { vcsEnvironment } from "~/state/vcs";

function statusKey(result: AsyncResult.AsyncResult<VcsStatusResult, unknown>): string {
  const status = AsyncResult.getOrElse(result, () => null);
  if (status === null) return "";
  const { refName, headSha, workingTree, aheadCount, behindCount } = status;
  const { fileCount, files, filesDigest, insertions, deletions } = workingTree;
  return [
    refName,
    headSha,
    aheadCount,
    behindCount,
    fileCount ?? files.length,
    filesDigest,
    insertions,
    deletions,
  ].join(":");
}

/** Changes when the checkout's branch, commits or changed files do, in the app or outside it. */
export function useGitStatusKey(environmentId: EnvironmentId, cwd: string): string {
  return useEnvironmentQuerySelector(
    vcsEnvironment.status({ environmentId, input: { cwd } }),
    statusKey,
  );
}
