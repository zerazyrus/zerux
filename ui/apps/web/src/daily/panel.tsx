import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { Suspense } from "react";

import { lazyPanel } from "~/lib/lazyPanel";

const ChangesPanel = lazyPanel(async () => ({
  default: (await import("./changes/ChangesPanel")).ChangesPanel,
}));
const GitGraphPanel = lazyPanel(async () => ({
  default: (await import("./git-graph/GitGraphPanel")).GitGraphPanel,
}));
const SftpPanel = lazyPanel(async () => ({
  default: (await import("./sftp/SftpPanel")).SftpPanel,
}));
const TaskPanel = lazyPanel(async () => ({
  default: (await import("./pms/TaskPanel")).TaskPanel,
}));

/** The right panel's tabs for daily work. */
export type DailySurfaceKind = "changes" | "graph" | "sftp" | "task";

export interface DailyPanelProps {
  readonly environmentId: EnvironmentId;
  readonly threadRef: ScopedThreadRef;
  readonly projectId: string | null;
  /** The folder the thread works in: its worktree, or the project itself. */
  readonly cwd: string;
  /** The project's own folder, which its worktrees share settings through. */
  readonly projectPath: string;
  readonly visible: boolean;
}

export function DailyPanel({
  kind,
  ...props
}: DailyPanelProps & { readonly kind: DailySurfaceKind }) {
  const Panel = { changes: ChangesPanel, graph: GitGraphPanel, sftp: SftpPanel, task: TaskPanel }[
    kind
  ];
  return (
    <Suspense fallback={null}>
      <Panel key={`${props.environmentId}:${props.cwd}`} {...props} />
    </Suspense>
  );
}
