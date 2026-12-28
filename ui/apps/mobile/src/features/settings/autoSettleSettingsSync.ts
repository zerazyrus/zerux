import type { EnvironmentId, ProjectId } from "@zerux/contracts/baseSchemas";
import type { ServerSettings } from "@zerux/contracts/settings";

export type AutoSettleSettings = Pick<ServerSettings, "sidebarAutoSettleAfterDays">;

interface AutoSettleSyncTarget {
  readonly environmentId: EnvironmentId;
  readonly projectId?: ProjectId | null;
  readonly label: string;
  readonly settings: AutoSettleSettings | null;
}

export function planAutoSettleSettingsSync(
  reference: {
    readonly environmentId: EnvironmentId;
    readonly projectId?: ProjectId | null;
    readonly settings: AutoSettleSettings;
  },
  targets: readonly AutoSettleSyncTarget[],
) {
  const patch: AutoSettleSettings = {
    sidebarAutoSettleAfterDays: reference.settings.sidebarAutoSettleAfterDays,
  };
  const mismatches = targets.filter(
    (target) =>
      (target.environmentId !== reference.environmentId ||
        target.projectId !== reference.projectId) &&
      target.settings !== null &&
      target.settings.sidebarAutoSettleAfterDays !== patch.sidebarAutoSettleAfterDays,
  );
  return { patch, mismatches };
}
