import type { ScopedThreadRef } from "@zerux/contracts";
import { describe, expect, it, vi } from "vite-plus/test";
import { remapFileCommentAnnotations } from "./fileCommentAnnotations";
import { resolveEditorSelectedLineRange } from "./FileSelectionToolbar";
import {
  resolveFilePreviewPath,
  shouldShowFileExplorer,
  workspaceAssetResource,
} from "./filePreviewMode";

describe("file comment annotations", () => {
  it("keeps an annotation range attached when Pierre remaps its anchor line", () => {
    expect(
      remapFileCommentAnnotations([
        {
          lineNumber: 20,
          metadata: {
            entries: [
              {
                id: "comment-1",
                kind: "comment",
                startLine: 7,
                endLine: 16,
                text: "Keep this guarded.",
              },
            ],
          },
        },
      ]),
    ).toEqual([
      {
        lineNumber: 20,
        metadata: {
          entries: [
            {
              id: "comment-1",
              kind: "comment",
              startLine: 11,
              endLine: 20,
              text: "Keep this guarded.",
            },
          ],
        },
      },
    ]);
  });
});

describe("resolveFilePreviewPath", () => {
  it.each([
    ["/repo/project", null],
    ["/repo/project/src/main.ts", "/repo/project/src/main.ts"],
  ])("opens %s in the appropriate workspace surface", (path, expected) => {
    const relativePath = resolveFilePreviewPath(path, "/repo/project");
    expect(relativePath).toBe(expected);
    if (expected === null) {
      expect(
        shouldShowFileExplorer({ relativePath, explorerOpen: false, attachmentOpen: false }),
      ).toBe(true);
    }
  });
});

describe("workspaceAssetResource", () => {
  const input = {
    kind: "workspace-file" as const,
    threadRef: {
      environmentId: "env" as ScopedThreadRef["environmentId"],
      threadId: "thread-1" as ScopedThreadRef["threadId"],
    },
    workspaceRoot: "/repo",
    absolutePath: "/repo/docs/index.html",
  };

  // regression: #21067 images outside the workspace load through the host media resource
  it("serves a file outside the workspace as host media and keeps workspace files on workspace access", () => {
    expect(
      workspaceAssetResource({ ...input, absolutePath: "/tmp/screenshots/shot.png", draft: false }),
    ).toEqual({ _tag: "media-file", threadId: "thread-1", path: "/tmp/screenshots/shot.png" });
    expect(workspaceAssetResource({ ...input, draft: false })).toEqual({
      _tag: "workspace-file",
      threadId: "thread-1",
      path: "/repo/docs/index.html",
    });
  });

  it("names the workspace root for a draft, which the server cannot resolve from a thread", () => {
    expect(workspaceAssetResource({ ...input, draft: true })).toEqual({
      _tag: "draft-workspace-file",
      cwd: "/repo",
      path: "/repo/docs/index.html",
    });
    expect(
      workspaceAssetResource({ ...input, absolutePath: "/tmp/screenshots/shot.png", draft: true }),
    ).toEqual({ _tag: "draft-workspace-file", cwd: "/repo", path: "/tmp/screenshots/shot.png" });
  });
});

describe("resolveEditorSelectedLineRange", () => {
  it("converts single, multi-line, trailing-column-0, backward, and multi selections", () => {
    expect(resolveEditorSelectedLineRange(undefined, 10)).toBeNull();
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 2, character: 4 }, end: { line: 2, character: 4 } }],
        10,
      ),
    ).toBeNull();
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 0, character: 2 }, end: { line: 0, character: 9 } }],
        10,
      ),
    ).toEqual({ startLine: 1, endLine: 1 });
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 1, character: 0 }, end: { line: 4, character: 0 } }],
        10,
      ),
    ).toEqual({ startLine: 2, endLine: 4 });
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 5, character: 3 }, end: { line: 2, character: 1 } }],
        10,
      ),
    ).toEqual({ startLine: 3, endLine: 6 });
    expect(
      resolveEditorSelectedLineRange(
        [
          { start: { line: 1, character: 0 }, end: { line: 2, character: 5 } },
          { start: { line: 6, character: 1 }, end: { line: 7, character: 0 } },
        ],
        10,
      ),
    ).toEqual({ startLine: 2, endLine: 7 });
  });
});
