import { projectEntryPath } from "@zerux/client-runtime/project-entry-path";
import { scopedThreadKey } from "@zerux/client-runtime/environment";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { isHostPath } from "@zerux/shared/path";

import { joinHostPath } from "~/components/files/filePath";
import { selectThreadRightPanelState, useRightPanelStore } from "~/rightPanelStore";

type RightPanels = ReturnType<typeof useRightPanelStore.getState>["byThreadKey"];

/** The file tab each thread showed last. The SFTP tab replaces it on screen, and acts on it. */
const shownFiles = new Map<string, string>();

function noteShownFiles(panels: RightPanels): void {
  for (const [thread, { activeSurfaceId }] of Object.entries(panels)) {
    if (activeSurfaceId?.startsWith("file:")) shownFiles.set(thread, activeSurfaceId);
  }
}

noteShownFiles(useRightPanelStore.getState().byThreadKey);
useRightPanelStore.subscribe(({ byThreadKey }, previous) => {
  if (byThreadKey !== previous.byThreadKey) noteShownFiles(byThreadKey);
});

/** The local path of the project file the thread showed last and still has open. */
export function useActiveLocalFile(threadRef: ScopedThreadRef, cwd: string): string | null {
  return useRightPanelStore((store) => {
    const { surfaces } = selectThreadRightPanelState(store.byThreadKey, threadRef);
    const files = surfaces.filter(
      (surface) =>
        surface.kind === "file" && !surface.attachment && !isHostPath(surface.relativePath),
    );
    const shown = shownFiles.get(scopedThreadKey(threadRef));
    const file = files.find(({ id }) => id === shown) ?? files.at(-1);
    return file?.kind === "file" ? joinHostPath(cwd, projectEntryPath(file.relativePath)) : null;
  });
}
