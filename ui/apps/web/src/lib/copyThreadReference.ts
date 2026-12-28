import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { scopeThreadRef } from "@zerux/client-runtime/environment";
import { formatFilePathForClipboard } from "@zerux/client-runtime/media-actions";
import {
  threadChipCopyTarget,
  type ThreadReferenceCopyTarget,
} from "@zerux/client-runtime/thread-reference";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ComposerContextClipboardFragment } from "@zerux/contracts/composerContextClipboard";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import {
  COMPOSER_CONTEXT_CLIPBOARD_MIME,
  encodeComposerContextFragment,
} from "@zerux/shared/composerContextClipboard";
import { resolvePathLinkTarget } from "@zerux/shared/fileLinks";
import { mSource, getMessages, msg } from "gt-react";
import { stackedThreadToast, toastManager } from "../components/ui/toast";
import type { DiffPanelSelection } from "../diffPanelStore";
import { type ClipboardTarget, writeTextToClipboard } from "../hooks/useCopyToClipboard";
import type { MessageResolver } from "../i18n/messages";
import type { RightPanelSurface } from "../rightPanelStore";

const COPY_FEEDBACK_TOAST_TIMEOUT_MS = 2_500;
let activeCopyFeedbackToastId: ReturnType<typeof toastManager.add> | null = null;

export interface CopyReferenceOptions {
  /** Show a brief confirmation toast naming what was copied (used for keyboard shortcuts and command palette). */
  readonly notifySuccess?: boolean;
}

export type ActiveReferenceCopyKind = "browser-url" | "file" | "folder" | "commit" | "thread";

export interface ActiveReferenceCopyTarget {
  readonly kind: ActiveReferenceCopyKind;
  readonly value: string;
  readonly description: string;
  readonly fragment?: ComposerContextClipboardFragment;
  readonly clipboardTarget: ClipboardTarget;
  readonly paletteTitle: string;
  readonly paletteSearchTerms: ReadonlyArray<string>;
  readonly successTitle: string;
  readonly failureTitle: string;
}

export interface ResolveActiveReferenceCopyTargetInput {
  readonly activeSurface: RightPanelSurface | null;
  readonly browserUrl?: string | null | undefined;
  readonly workspaceRoot?: string | null | undefined;
  readonly diffSelection?: DiffPanelSelection | null | undefined;
  readonly sideThreadTitle?: string | null | undefined;
  readonly panelEnvironmentId?: EnvironmentId | null | undefined;
  readonly thread: {
    readonly threadRef: ScopedThreadRef;
    readonly title: string;
  } | null;
  readonly hostedAppUrl?: string | undefined;
}

function threadCopyTarget(
  target: ThreadReferenceCopyTarget,
  resolve: MessageResolver,
): ActiveReferenceCopyTarget {
  return {
    kind: "thread",
    value: target.value,
    description: target.description,
    ...(target.fragment === undefined ? {} : { fragment: target.fragment }),
    clipboardTarget: {
      target: target.clipboardTarget,
      unavailableMessage: msg("Clipboard API is unavailable while copying thread."),
      failureMessage: msg("Failed to copy thread to the clipboard."),
    },
    paletteTitle: resolve(msg("Copy thread")),
    paletteSearchTerms: ["copy", "thread", "thread id", "link", "reference"],
    successTitle: target.successTitle,
    failureTitle: target.failureTitle,
  };
}

function filePathCopyTarget(
  relativePath: string,
  workspaceRoot: string | null | undefined,
  resolve: MessageResolver,
): ActiveReferenceCopyTarget {
  const value = formatFilePathForClipboard(
    relativePath,
    resolvePathLinkTarget(relativePath, workspaceRoot ?? ""),
  );
  return {
    kind: "file",
    value,
    description: value,
    clipboardTarget: {
      target: "file path",
      unavailableMessage: msg("Clipboard API is unavailable while copying file path."),
      failureMessage: msg("Failed to copy file path to the clipboard."),
    },
    paletteTitle: resolve(msg("Copy file path")),
    paletteSearchTerms: ["copy", "file", "path", "link", "reference"],
    successTitle: resolve(msg("File path copied")),
    failureTitle: resolve(msg("Failed to copy file path")),
  };
}

/**
 * Resolves what `thread.copyReference` (Cmd/Ctrl+Shift+C) should copy.
 * An open right-panel surface with its own URL, path, commit, or thread takes priority;
 * otherwise this falls back to the active thread's linked PR or thread link.
 */
export function resolveActiveReferenceCopyTarget(
  input: ResolveActiveReferenceCopyTargetInput,
  resolve: MessageResolver = mSource,
): ActiveReferenceCopyTarget | null {
  const { activeSurface } = input;
  if (activeSurface !== null) {
    switch (activeSurface.kind) {
      case "preview": {
        const url = input.browserUrl?.trim() ?? "";
        if (url.length > 0) {
          return {
            kind: "browser-url",
            value: url,
            description: url,
            clipboardTarget: {
              target: "browser URL",
              unavailableMessage: msg("Clipboard API is unavailable while copying browser URL."),
              failureMessage: msg("Failed to copy browser URL to the clipboard."),
            },
            paletteTitle: resolve(msg("Copy browser URL")),
            paletteSearchTerms: ["copy", "browser", "preview", "url", "link", "reference"],
            successTitle: resolve(msg("Browser URL copied")),
            failureTitle: resolve(msg("Failed to copy browser URL")),
          };
        }
        break;
      }
      case "file": {
        if (
          activeSurface.attachment === undefined &&
          activeSurface.relativePath.trim().length > 0
        ) {
          return filePathCopyTarget(activeSurface.relativePath, input.workspaceRoot, resolve);
        }
        break;
      }
      case "files": {
        const workspaceRoot = input.workspaceRoot?.trim() ?? "";
        if (workspaceRoot.length > 0) {
          const value = formatFilePathForClipboard(workspaceRoot);
          return {
            kind: "folder",
            value,
            description: value,
            clipboardTarget: {
              target: "folder path",
              unavailableMessage: msg("Clipboard API is unavailable while copying folder path."),
              failureMessage: msg("Failed to copy folder path to the clipboard."),
            },
            paletteTitle: resolve(msg("Copy folder path")),
            paletteSearchTerms: ["copy", "folder", "directory", "path", "files", "reference"],
            successTitle: resolve(msg("Folder path copied")),
            failureTitle: resolve(msg("Failed to copy folder path")),
          };
        }
        break;
      }
      case "diff": {
        const selection = input.diffSelection;
        if (
          selection?.kind === "turn" &&
          selection.filePath &&
          selection.filePath.trim().length > 0
        ) {
          return filePathCopyTarget(selection.filePath, input.workspaceRoot, resolve);
        }
        if (selection?.kind === "commit" && selection.sha.trim().length > 0) {
          return {
            kind: "commit",
            value: selection.sha,
            description: selection.sha,
            clipboardTarget: {
              target: "commit SHA",
              unavailableMessage: msg("Clipboard API is unavailable while copying commit SHA."),
              failureMessage: msg("Failed to copy commit SHA to the clipboard."),
            },
            paletteTitle: resolve(msg("Copy commit SHA")),
            paletteSearchTerms: ["copy", "commit", "sha", "hash", "diff", "reference"],
            successTitle: resolve(msg("Commit SHA copied")),
            failureTitle: resolve(msg("Failed to copy commit SHA")),
          };
        }
        break;
      }
      case "thread": {
        if (input.panelEnvironmentId) {
          const ref = scopeThreadRef(input.panelEnvironmentId, activeSurface.threadId);
          return threadCopyTarget(
            threadChipCopyTarget(ref, input.sideThreadTitle ?? "", input.hostedAppUrl, resolve),
            resolve,
          );
        }
        break;
      }
      case "subagents":
      case "terminal":
        break;
    }
  }

  if (input.thread === null) return null;
  return threadCopyTarget(
    threadChipCopyTarget(input.thread.threadRef, input.thread.title, input.hostedAppUrl, resolve),
    resolve,
  );
}

function showCopySuccessToast(title: string, description: string): void {
  if (activeCopyFeedbackToastId !== null) {
    toastManager.close(activeCopyFeedbackToastId);
  }
  activeCopyFeedbackToastId = toastManager.add(
    stackedThreadToast({
      type: "success",
      title,
      description,
      timeout: COPY_FEEDBACK_TOAST_TIMEOUT_MS,
    }),
  );
}

export async function copyActiveReference(
  target: ActiveReferenceCopyTarget,
  options?: CopyReferenceOptions,
): Promise<void> {
  const fragment = target.fragment ? encodeComposerContextFragment(target.fragment) : null;
  try {
    const didCopy = await writeTextToClipboard(
      target.value,
      target.clipboardTarget,
      fragment ? { [COMPOSER_CONTEXT_CLIPBOARD_MIME]: fragment } : undefined,
    );
    if (didCopy && options?.notifySuccess) {
      showCopySuccessToast(target.successTitle, target.description);
    }
  } catch (error) {
    console.error(error);
    const m = await getMessages();
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title: target.failureTitle,
        description: thrownErrorMessage(error, m) ?? m(msg("An error occurred.")),
      }),
    );
  }
}

export async function copyThreadReference(
  target: ThreadReferenceCopyTarget,
  options?: CopyReferenceOptions,
): Promise<void> {
  const fragment = target.fragment ? encodeComposerContextFragment(target.fragment) : null;
  try {
    const didCopy = await writeTextToClipboard(
      target.value,
      {
        target: target.clipboardTarget,
        unavailableMessage: msg("Clipboard API is unavailable while copying thread."),
        failureMessage: msg("Failed to copy thread to the clipboard."),
      },
      fragment ? { [COMPOSER_CONTEXT_CLIPBOARD_MIME]: fragment } : undefined,
    );
    if (didCopy && options?.notifySuccess) {
      showCopySuccessToast(target.successTitle, target.description);
    }
  } catch (error) {
    console.error(error);
    const m = await getMessages();
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title: target.failureTitle,
        description: thrownErrorMessage(error, m) ?? m(msg("An error occurred.")),
      }),
    );
  }
}
