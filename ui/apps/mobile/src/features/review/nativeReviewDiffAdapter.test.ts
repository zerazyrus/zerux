import { describe, expect, it, vi } from "vite-plus/test";
import { diffWordsWithSpace } from "diff";

import {
  buildNativeReviewDiffData,
  buildReviewCommentPatch,
  getCachedNativeReviewDiffData,
} from "./nativeReviewDiffAdapter";
import {
  parseReviewInlineComments,
  relocateDraftReviewComments,
  reviewCommentComposerDraft,
  type ReviewInlineComment,
} from "./reviewCommentSelection";
import { buildReviewParsedDiff } from "./reviewModel";

vi.mock("diff", { spy: true });

function makeComment(text: string): ReviewInlineComment {
  return {
    id: "comment-1",
    sectionId: "git:working-tree",
    sectionTitle: "Dirty worktree",
    filePath: "example.ts",
    startIndex: 0,
    endIndex: 0,
    rangeLabel: "-1",
    text,
    diff: "@@ -1,1 +1,0 @@\n-const before = 1;",
  };
}

function filesPatch(paths: ReadonlyArray<string>) {
  return paths
    .map((path) =>
      [
        `diff --git a/${path} b/${path}`,
        `--- a/${path}`,
        `+++ b/${path}`,
        "@@ -1,2 +1,2 @@",
        '-const first = renderPanel({ label: "before", enabled: true });',
        '-const second = renderPanel({ label: "before", enabled: true });',
        '+const first = renderPanel({ label: "after", enabled: true });',
        '+const second = renderPanel({ label: "after", enabled: true });',
      ].join("\n"),
    )
    .join("\n");
}

describe("getCachedNativeReviewDiffData", () => {
  it("refreshes cached notices when the language changes without a new diff", () => {
    const parsedDiff = buildReviewParsedDiff(filesPatch(["file.ts"]), "locale");
    if (parsedDiff.kind !== "files") throw new Error("Expected a file");
    const file = { ...parsedDiff.files[0]!, rows: [], changeType: "rename-pure" as const };
    const input = { parsedDiff: { ...parsedDiff, files: [file] } };
    const before = getCachedNativeReviewDiffData(input);
    expect(before.rows.find((row) => row.kind === "notice")?.text).toBe(
      "This file was renamed without modifications.",
    );
    const after = getCachedNativeReviewDiffData({
      ...input,
      locale: "de",
      resolve: () => "Umbenannt",
    });
    expect(after.rows.find((row) => row.kind === "notice")?.text).toBe("Umbenannt");
  });

  it("keeps cached IDs and targets local to each parsed section and file layout", () => {
    const original = filesPatch(["example.ts", "second.ts"]);
    const variants = [
      buildReviewParsedDiff(original, "first-section"),
      buildReviewParsedDiff(original, "second-section"),
      buildReviewParsedDiff(
        filesPatch(["inserted.ts", "example.ts", "second.ts"]),
        "first-section",
      ),
      buildReviewParsedDiff(filesPatch(["second.ts", "example.ts"]), "first-section"),
      buildReviewParsedDiff(filesPatch(["example.ts"]), "first-section"),
      buildReviewParsedDiff(
        original.replaceAll("@@ -1,2 +1,2 @@", "@@ -7,2 +12,2 @@"),
        "first-section",
      ),
    ];
    for (const diff of [...variants, variants[0]!]) {
      const input = { parsedDiff: diff, comments: [makeComment("Coordinates")] };
      expect(getCachedNativeReviewDiffData(input)).toEqual(buildNativeReviewDiffData(input));
    }
  });

  it("keeps a queued comment on the line it quotes when the diff refreshes", () => {
    const addedLinesPatch = (lines: ReadonlyArray<string>) =>
      [
        "diff --git a/a b/a",
        "--- a/a",
        "+++ b/a",
        `@@ -0,0 +1,${lines.length} @@`,
        ...lines.map((line) => `+${line}`),
      ].join("\n");
    const comment: ReviewInlineComment = {
      ...makeComment("On THREE"),
      filePath: "a",
      startIndex: 2,
      endIndex: 2,
      rangeLabel: "+3",
      diff: "@@ -0,0 +3,1 @@\n+THREE",
    };
    const rowsAfter = (lines: ReadonlyArray<string>) =>
      getCachedNativeReviewDiffData({
        parsedDiff: buildReviewParsedDiff(addedLinesPatch(lines), "git:working-tree"),
        comments: [comment],
      }).rows.flatMap((row) =>
        row.kind === "line"
          ? [`line ${row.newLineNumber}: ${row.content}`]
          : row.kind === "comment"
            ? [`comment: ${row.commentText}`]
            : [],
      );

    expect(rowsAfter(["one", "two", "THREE"])).toEqual([
      "line 1: one",
      "line 2: two",
      "line 3: THREE",
      "comment: On THREE",
    ]);
    expect(rowsAfter(["new", "one", "two", "THREE"])).toEqual([
      "line 1: new",
      "line 2: one",
      "line 3: two",
      "line 4: THREE",
      "comment: On THREE",
    ]);
    expect(rowsAfter(["one"])).toEqual(["line 1: one"]);

    // The queued record itself follows, so its chip and the sent message name the new line.
    const filesFor = (lines: ReadonlyArray<string>) => {
      const parsed = buildReviewParsedDiff(addedLinesPatch(lines), "git:working-tree");
      return parsed.kind === "files" ? parsed.files : [];
    };
    const before = filesFor(["one", "two", "THREE"])[0]!;
    const draft = reviewCommentComposerDraft(
      {
        sectionId: "git:working-tree",
        sectionTitle: "Dirty worktree",
        filePath: "a",
        lines: before.rows.filter((row) => row.kind === "line"),
        startIndex: 2,
        endIndex: 2,
      },
      "On THREE",
    );
    const moved = relocateDraftReviewComments(
      draft.text,
      { version: 1, records: draft.records },
      "git:working-tree",
      filesFor(["new", "one", "two", "THREE"]),
    );
    expect(moved?.text).toContain("[a +4]");
    expect(parseReviewInlineComments(moved!.text, moved!.context)).toMatchObject([
      { startIndex: 3, endIndex: 3, rangeLabel: "+4", diff: "@@ -0,0 +4,1 @@\n+THREE" },
    ]);
  });
});

describe("buildReviewCommentPatch", () => {
  it("keeps a decoded tab in the filename of a chat diff excerpt", () => {
    const filePath = "review\tnotes.ts";
    const patch = buildReviewCommentPatch({
      id: "comment-tab",
      sectionId: "turn:1",
      sectionTitle: "Turn 1",
      filePath,
      startIndex: 0,
      endIndex: 1,
      rangeLabel: "L1",
      text: "Review this change",
      diff: "@@ -1 +1 @@\n-before\n+after",
    });

    const parsed = buildReviewParsedDiff(patch, "comment-tab");
    expect(parsed.kind === "files" ? parsed.files[0]?.path : null).toBe(filePath);
  });
});

describe("buildNativeReviewDiffData word comparison bound", () => {
  function modifiedFilePatch(pairCount: number, contextCount = 0) {
    const lineCount = pairCount + contextCount;
    return [
      "diff --git a/example.ts b/example.ts",
      "--- a/example.ts",
      "+++ b/example.ts",
      `@@ -1,${lineCount} +1,${lineCount} @@`,
      ...Array.from({ length: contextCount }, (_, index) => ` const context${index} = true;`),
      ...Array.from(
        { length: pairCount },
        (_, index) => `-const value${index} = renderPanel({ label: "before", enabled: true });`,
      ),
      ...Array.from(
        { length: pairCount },
        (_, index) => `+const value${index} = renderPanel({ label: "after", enabled: true });`,
      ),
    ].join("\n");
  }

  it("bounds eager word comparisons without truncating a large modified file", () => {
    const parsedDiff = buildReviewParsedDiff(modifiedFilePatch(20_000), "native-word-bound");
    const comparisons = vi.mocked(diffWordsWithSpace).mockClear();
    const data = buildNativeReviewDiffData(parsedDiff);

    expect(comparisons).toHaveBeenCalledTimes(1_000);
    expect(data).toMatchObject({ additions: 20_000, deletions: 20_000 });
    const lines = data.rows.filter((row) => row.kind === "line");
    expect(lines).toHaveLength(40_000);
    expect(data.rows.some((row) => row.kind === "notice")).toBe(false);
    for (const offset of [0, 20_000]) {
      expect(lines[offset]?.wordDiffRanges?.length).toBeGreaterThan(0);
      expect(lines[offset + 999]?.wordDiffRanges?.length).toBeGreaterThan(0);
      expect(lines[offset + 1_000]?.wordDiffRanges).toBeUndefined();
    }
    expect(lines.at(-1)).toMatchObject({
      content: 'const value19999 = renderPanel({ label: "after", enabled: true });',
      newLineNumber: 20_000,
    });
    expect(data.commentTargetsByRowId.size).toBe(40_000);
    expect(data.commentTargetsByRowId.get(lines.at(-1)!.id)?.lineIndex).toBe(39_999);
  });
});

describe("buildNativeReviewDiffData rewritten line pairs", () => {
  function pairsPatch(pairs: ReadonlyArray<readonly [string, string]>) {
    return [
      "diff --git a/pairs.ts b/pairs.ts",
      "--- a/pairs.ts",
      "+++ b/pairs.ts",
      `@@ -1,${pairs.length} +1,${pairs.length} @@`,
      ...pairs.map(([deletion]) => `-${deletion}`),
      ...pairs.map(([, addition]) => `+${addition}`),
    ].join("\n");
  }

  function highlights(pairs: ReadonlyArray<readonly [string, string]>) {
    const data = buildNativeReviewDiffData(buildReviewParsedDiff(pairsPatch(pairs), "pairs"));
    return data.rows
      .filter((row) => row.kind === "line")
      .map((row) => row.wordDiffRanges?.map((range) => row.content!.slice(range.start, range.end)));
  }

  it("skips word matching for pairs no highlight can fit, still charging the pair budget", () => {
    const rewritten = Array.from(
      { length: 1_000 },
      (_, index) =>
        [`return legacyValue${index} ?? fallback;`, `throw new Error("x${index}");`] as const,
    );
    const similar = ['const label = "before";', 'const label = "after";'] as const;
    const comparisons = vi.mocked(diffWordsWithSpace).mockClear();
    const lines = highlights([...rewritten, similar]);

    expect(comparisons.mock.calls.length, "rewritten pairs reached jsdiff").toBe(0);
    expect(lines.every((ranges) => ranges === undefined)).toBe(true);
  });

  it("keeps highlights at the coverage and range limits and on one side of an uneven edit", () => {
    const pairs = [
      // 9 of 20 non-space characters change on each side: exactly 45%, then 50%.
      ["bbbbbbbbb aaaaaaaaaaa", "aaaaaaaaaaa ccccccccc"],
      ["aaaaaaaaaa bbbbbbbbbb", "aaaaaaaaaa cccccccccc"],
      ["aa, bb, cc, dd, ee", "aa; bb; cc; dd; ee"],
      ["aa, bb, cc, dd, ee, ff", "aa; bb; cc; dd; ee; ff"],
      ["value = old;", "value = completelyDifferentName();"],
    ] as const;
    const lines = highlights(pairs);

    expect(lines.slice(0, pairs.length), "deletion highlights").toEqual([
      ["bbbbbbbbb"],
      undefined,
      [",", ",", ",", ","],
      undefined,
      ["old"],
    ]);
    expect(lines.slice(pairs.length), "addition highlights").toEqual([
      ["ccccccccc"],
      undefined,
      [";", ";", ";", ";"],
      undefined,
      undefined,
    ]);
  });
});
