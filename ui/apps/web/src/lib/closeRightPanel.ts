import type { ScopedThreadRef } from "@zerux/contracts";

import {
  floatPanelSurfaceOnClose,
  panelSurfaceMiniPlayerSource,
} from "../components/preview/agentOpenedPreviews";
import { getClientSettings } from "../hooks/useSettings";
import { readThreadPreviewState } from "../previewStateStore";
import { type RightPanelSurface, useRightPanelStore } from "../rightPanelStore";

/** Closes the thread's panel, floating the browser that `activeSurface` shows. */
export function closeRightPanel(
  threadRef: ScopedThreadRef,
  activeSurface: RightPanelSurface | null,
): void {
  const source = panelSurfaceMiniPlayerSource(activeSurface);
  if (source) {
    floatPanelSurfaceOnClose(threadRef, source, {
      autoShowFloatingPreview: getClientSettings().browserAutoShowFloatingPreview,
      previewState: readThreadPreviewState(threadRef),
    });
  }
  const panels = useRightPanelStore.getState();
  panels.setMaximized(threadRef, false);
  panels.close(threadRef);
}
