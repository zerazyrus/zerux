import type { EnvironmentId, ProjectId } from "@zerux/contracts/baseSchemas";
import type { EditorId } from "@zerux/contracts/editor";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import type { PreviewAnnotationPayload } from "@zerux/contracts/ipc";
import type { ResolvedKeybindingsConfig } from "@zerux/contracts/keybindings";
import type { ProjectScript } from "@zerux/contracts/project";
import { scopedThreadKey } from "@zerux/client-runtime/environment";
import { Suspense } from "react";
import SideThreadPane from "./SideThreadPane";
import { ThreadSubagentsPanel } from "./ThreadSubagentsPanel";
import type { ComposerImageAttachment, DraftId } from "../../composerDraftStore";
import type { ShortcutMatchContext } from "../../keybindings";
import { lazyPanel } from "../../lib/lazyPanel";
import { DailyPanel } from "../../daily/panel";
import type { SideChatParentPanel } from "../../lib/sideChatPane";
import {
  type FileTabMode,
  type RightPanelSurface,
  useRightPanelStore,
} from "../../rightPanelStore";
import {
  PersistentThreadTerminalPanel,
  type PersistentThreadTerminalPanelProps,
} from "../PersistentThreadTerminals";
import { getConfiguredPreviewUrls } from "../preview/previewEmptyStateLogic";

const PreviewPanel = lazyPanel(async () => ({
  default: (await import("../preview/PreviewPanel")).PreviewPanel,
}));
const DiffPanel = lazyPanel(() => import("../DiffPanel"));
const FilePreviewPanel = lazyPanel(() => import("../files/FilePreviewPanel"));

type RightPanelTerminalProps = Omit<
  PersistentThreadTerminalPanelProps,
  "visible" | "threadRef" | "surface"
>;

interface RightPanelFileProps {
  readonly onAttachFile?: ((readFile: () => Promise<File>) => Promise<void>) | undefined;
  readonly projectName: string | null;
  readonly projectId: ProjectId | null;
  readonly projectPath: string | undefined;
  readonly workspaceRoot: string | undefined;
  readonly availableEditors: ReadonlyArray<EditorId>;
  readonly pendingSurfaceIds: ReadonlySet<string>;
  readonly onOpenFile: (relativePath: string, tabMode?: FileTabMode) => void;
  readonly onPendingChange: (relativePath: string, pending: boolean) => void;
}

interface RightPanelSurfaceContentProps {
  readonly surface: RightPanelSurface | null;
  readonly activeSurfaceId: string | null;
  readonly threadRef: ScopedThreadRef;
  /** Null for a new thread that has no server thread yet. */
  readonly serverThreadRef: ScopedThreadRef | null;
  readonly environmentId: EnvironmentId;
  readonly visible: boolean;
  readonly composerDraftTarget: ScopedThreadRef | DraftId;
  readonly keybindings: ResolvedKeybindingsConfig;
  readonly previewScripts: ReadonlyArray<ProjectScript> | undefined;
  readonly workspaceMutationId: string | null;
  /** What the diff is read under, as the Changes totals are; see `useWorkspaceRevision`. */
  readonly workspaceRevision: string | null;
  readonly getShortcutContext: () => ShortcutMatchContext;
  readonly onSendAnnotation: (
    annotation: PreviewAnnotationPayload,
    image: ComposerImageAttachment | null,
  ) => void;
  readonly onCloseSurface: (surface: RightPanelSurface) => void;
  readonly terminal: RightPanelTerminalProps;
  readonly files: RightPanelFileProps;
  readonly sideChatParentPanel: SideChatParentPanel;
  readonly onBackToSubagents?: (() => void) | undefined;
  readonly onOpenInMainView?:
    | ((surface: Extract<RightPanelSurface, { kind: "thread" }>) => void)
    | undefined;
}

type FilePanelSurface = Extract<RightPanelSurface, { kind: "files" | "file" }>;

const isAttachmentSurface = (surface: FilePanelSurface): boolean =>
  surface.kind === "file" && surface.attachment !== undefined;

/** The selected tab's content; workspace file tabs share one panel, attachments get their own. */
export function RightPanelSurfaceContent(props: RightPanelSurfaceContentProps) {
  const { surface, files } = props;
  const activeFile = surface?.kind === "files" || surface?.kind === "file" ? surface : null;
  const filePanel =
    activeFile &&
    (isAttachmentSurface(activeFile) || (files.projectName !== null && files.workspaceRoot))
      ? activeFile
      : null;
  const attachment = filePanel?.kind === "file" ? filePanel.attachment : undefined;
  return (
    <>
      <SelectedSurface {...props} />
      {filePanel ? (
        <Suspense
          key={`${props.environmentId}:${
            attachment ? `attachment:${attachment.id}` : files.workspaceRoot
          }`}
          fallback={null}
        >
          <FilePanel {...props} surface={filePanel} />
        </Suspense>
      ) : null}
    </>
  );
}

function FilePanel(props: RightPanelSurfaceContentProps & { readonly surface: FilePanelSurface }) {
  const { surface, files, threadRef } = props;
  const attachment = surface.kind === "file" ? surface.attachment : undefined;
  return (
    <FilePreviewPanel
      environmentId={props.environmentId}
      cwd={files.workspaceRoot ?? ""}
      projectName={files.projectName ?? ""}
      projectId={files.projectId ?? undefined}
      threadRef={threadRef}
      composerDraftTarget={props.composerDraftTarget}
      keybindings={props.keybindings}
      availableEditors={files.availableEditors}
      openInShortcutEnabled={props.visible}
      relativePath={surface.kind === "file" ? surface.relativePath : null}
      {...(attachment ? { attachment } : {})}
      revealLine={surface.kind === "file" ? (surface.revealLine ?? null) : null}
      revealRequestId={surface.kind === "file" ? surface.revealRequestId : 0}
      onOpenFile={files.onOpenFile}
      onAttachFile={files.onAttachFile}
      onNavigateFolder={(relativePath, folderTrail, keepSource) =>
        useRightPanelStore
          .getState()
          .navigateFolder(threadRef, surface.id, relativePath, folderTrail, keepSource)
      }
      folderTrail={surface.folderTrail}
      onPendingChange={files.onPendingChange}
      selectedFilePending={surface.kind === "file" && files.pendingSurfaceIds.has(surface.id)}
      workspaceMutationId={props.workspaceMutationId}
    />
  );
}

function SelectedSurface(props: RightPanelSurfaceContentProps) {
  const { surface, threadRef, visible, onCloseSurface } = props;
  if (surface === null) return null;
  switch (surface.kind) {
    case "preview":
      return (
        <Suspense fallback={null}>
          <PreviewPanel
            mode="embedded"
            threadRef={threadRef}
            tabId={surface.resourceId}
            configuredUrls={getConfiguredPreviewUrls(props.previewScripts)}
            visible={visible}
            onSendAnnotation={props.onSendAnnotation}
          />
        </Suspense>
      );
    case "terminal":
      return (
        <PersistentThreadTerminalPanel
          {...props.terminal}
          visible={visible}
          threadRef={threadRef}
          surface={surface}
        />
      );
    case "diff":
      return (
        <Suspense fallback={null}>
          <DiffPanel
            key={scopedThreadKey(threadRef)}
            mode="embedded"
            threadRef={props.serverThreadRef}
            composerDraftTarget={props.composerDraftTarget}
            workspaceMutationId={props.workspaceRevision}
            visible={visible}
          />
        </Suspense>
      );
    case "subagents":
      return <ThreadSubagentsPanel key={scopedThreadKey(threadRef)} threadRef={threadRef} />;
    case "thread":
      // Not lazy: revealing a suspended tiptap editor tears down its view and crashes the composer.
      return (
        <SideThreadPane
          key={surface.id}
          parentRef={threadRef}
          surface={surface}
          parentPanel={props.sideChatParentPanel}
          onClose={() => onCloseSurface(surface)}
          onBackToSubagents={props.onBackToSubagents}
          onOpenInMainView={
            props.onOpenInMainView ? () => props.onOpenInMainView?.(surface) : undefined
          }
        />
      );
    case "changes":
    case "graph":
    case "sftp":
    case "task": {
      const { projectId, projectPath, workspaceRoot } = props.files;
      if (!workspaceRoot) return null;
      return (
        <DailyPanel
          kind={surface.kind}
          environmentId={props.environmentId}
          threadRef={threadRef}
          projectId={projectId}
          cwd={workspaceRoot}
          projectPath={projectPath ?? workspaceRoot}
          visible={visible}
        />
      );
    }
    case "files":
    case "file":
      return null;
  }
}
