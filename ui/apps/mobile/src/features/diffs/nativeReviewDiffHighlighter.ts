import { tokenizeCode, type HighlightScheme, type TokenizedCode } from "../../lib/highlights";
import type { NativeReviewDiffFile } from "./nativeReviewDiffTypes";
import type { NativeReviewDiffRow, NativeReviewDiffToken } from "./nativeReviewDiffSurface";
import { diffHighlightTraceId, traceDiffHighlight } from "./nativeReviewDiffTrace";

interface NativeReviewDiffLineRow extends NativeReviewDiffRow {
  readonly kind: "line";
  readonly fileId: string;
  readonly content: string;
}

export interface HighlightNativeReviewDiffVisibleRowsInput {
  readonly rows: ReadonlyArray<NativeReviewDiffRow>;
  readonly files: ReadonlyArray<NativeReviewDiffFile>;
  readonly scheme: HighlightScheme;
  readonly firstRowIndex: number;
  readonly lastRowIndex: number;
  readonly overscanRows?: number;
  readonly maxRows?: number;
  readonly alreadyHighlightedRowIds?: ReadonlySet<string>;
  readonly collapsedFileIds?: ReadonlySet<string>;
  readonly signal?: AbortSignal;
}

export interface NativeReviewDiffHighlightResult {
  readonly tokensByRowId: Record<string, ReadonlyArray<NativeReviewDiffToken>>;
  readonly rowCount: number;
  readonly durationMs: number;
}

const NATIVE_REVIEW_DIFF_VISIBLE_OVERSCAN_ROWS = 160;
const NATIVE_REVIEW_DIFF_VISIBLE_MAX_ROWS = 360;
function isHighlightableLineRow(row: NativeReviewDiffRow): row is NativeReviewDiffLineRow {
  return row.kind === "line" && typeof row.fileId === "string" && typeof row.content === "string";
}

function hasConsecutiveLineNumbers(
  previous: number | null | undefined,
  next: number | null | undefined,
): boolean {
  return typeof previous === "number" && typeof next === "number" && next === previous + 1;
}

// Native lexing is non-incremental. Cache theme-independent raw records, never
// expanded token objects for an entire large file. Bound both entry count and bytes.
const MAX_TOKEN_CACHE_BYTES = 64 * 1024 * 1024;
const MAX_TOKEN_CACHE_ENTRIES = 8;
// LRU entries own only token data; diff rows can collect independently.
const tokenCacheKeys = new WeakMap<object, object>();
const tokenCache = new Map<object, { language: string; tokens: TokenizedCode }>();
let tokenCacheBytes = 0;

function getTokenCacheKey(segment: SourceSegment): object {
  let key = tokenCacheKeys.get(segment);
  if (!key) {
    key = {};
    tokenCacheKeys.set(segment, key);
  }
  return key;
}

function getCachedTokens(
  cacheKey: object,
  segment: SourceSegment,
  language: string,
): TokenizedCode {
  const cached = tokenCache.get(cacheKey);
  if (cached) {
    tokenCache.delete(cacheKey);
    tokenCacheBytes -= cached.tokens.byteLength;
    if (cached.language === language) {
      tokenCache.set(cacheKey, cached);
      tokenCacheBytes += cached.tokens.byteLength;
      return cached.tokens;
    }
  }
  const tokens = tokenizeCode(segment.rows.map((row) => row.content).join("\n"), language);
  if (tokens.byteLength <= MAX_TOKEN_CACHE_BYTES) {
    tokenCache.set(cacheKey, { language, tokens });
    tokenCacheBytes += tokens.byteLength;
  }
  while (tokenCacheBytes > MAX_TOKEN_CACHE_BYTES || tokenCache.size > MAX_TOKEN_CACHE_ENTRIES) {
    const oldest = tokenCache.keys().next().value!;
    tokenCacheBytes -= tokenCache.get(oldest)!.tokens.byteLength;
    tokenCache.delete(oldest);
  }
  return tokens;
}

type DiffSide = "old" | "new";

interface SourceSegment {
  readonly fileId: string;
  readonly side: DiffSide;
  readonly rows: NativeReviewDiffLineRow[];
}

// Row arrays are immutable snapshots; comments and hidden hunks retain source context.
const sourceSegmentsCache = new WeakMap<
  ReadonlyArray<NativeReviewDiffRow>,
  Map<string, { readonly segment: SourceSegment; readonly index: number }>
>();

function getSourceSegments(rows: ReadonlyArray<NativeReviewDiffRow>) {
  const cached = sourceSegmentsCache.get(rows);
  if (cached) return cached;

  const segmentsByRowId = new Map<
    string,
    { readonly segment: SourceSegment; readonly index: number }
  >();
  for (const side of ["old", "new"] as const) {
    let segment: SourceSegment | undefined;
    for (const row of rows) {
      if (row.kind === "comment" || row.kind === "hunk") continue;
      if (!isHighlightableLineRow(row)) {
        segment = undefined;
        continue;
      }
      if (row.change === (side === "old" ? "add" : "delete")) continue;

      const previous = segment?.rows.at(-1);
      const lineNumber = side === "old" ? row.oldLineNumber : row.newLineNumber;
      const previousLineNumber = side === "old" ? previous?.oldLineNumber : previous?.newLineNumber;
      if (
        !segment ||
        segment.fileId !== row.fileId ||
        !hasConsecutiveLineNumbers(previousLineNumber, lineNumber)
      ) {
        // A gap has no known incoming grammar state. Highlight the available
        // fragment independently; never join it to an earlier, incomplete hunk.
        segment = { fileId: row.fileId, side, rows: [] };
      }
      if (displaySide(row) === side) {
        segmentsByRowId.set(row.id, { segment, index: segment.rows.length });
      }
      segment.rows.push(row);
    }
  }
  sourceSegmentsCache.set(rows, segmentsByRowId);
  return segmentsByRowId;
}

function displaySide(row: NativeReviewDiffLineRow): DiffSide {
  // Unified context rows have one token array. Match the NEW side, while OLD
  // context still advances deletion grammar independently.
  return row.change === "delete" ? "old" : "new";
}

function createFileMap(files: ReadonlyArray<NativeReviewDiffFile>) {
  return new Map(files.map((file) => [file.id, file]));
}

function clampRowIndex(index: number, rows: ReadonlyArray<NativeReviewDiffRow>) {
  if (rows.length === 0) {
    return 0;
  }

  return Math.min(rows.length - 1, Math.max(0, Math.floor(index)));
}

function makePlainTokenFallback(
  row: NativeReviewDiffLineRow,
): ReadonlyArray<NativeReviewDiffToken> {
  return [{ content: row.content || " ", color: null, fontStyle: null }];
}

export async function highlightNativeReviewDiffVisibleRows(
  input: HighlightNativeReviewDiffVisibleRowsInput,
): Promise<NativeReviewDiffHighlightResult> {
  const request = diffHighlightTraceId(input);
  traceDiffHighlight("highlight-start", {
    request,
    first: input.firstRowIndex,
    last: input.lastRowIndex,
    overscan: input.overscanRows ?? NATIVE_REVIEW_DIFF_VISIBLE_OVERSCAN_ROWS,
  });
  if (input.signal?.aborted) {
    return {
      tokensByRowId: {},
      rowCount: 0,
      durationMs: 0,
    };
  }

  const startedAt = performance.now();
  const fileMap = createFileMap(input.files);
  const overscanRows = input.overscanRows ?? NATIVE_REVIEW_DIFF_VISIBLE_OVERSCAN_ROWS;
  const maxRows = input.maxRows ?? NATIVE_REVIEW_DIFF_VISIBLE_MAX_ROWS;
  const startIndex = clampRowIndex(input.firstRowIndex - overscanRows, input.rows);
  const endIndex = clampRowIndex(input.lastRowIndex + overscanRows, input.rows);
  const visibleStartIndex = clampRowIndex(input.firstRowIndex, input.rows);
  const visibleEndIndex = clampRowIndex(input.lastRowIndex, input.rows);
  const visibleFileIds = new Set<string>();
  // Overscan warms visible files without tokenizing unrelated neighbors.
  // Headers and already-highlighted rows still identify files in the viewport.
  for (let rowIndex = visibleStartIndex; rowIndex <= visibleEndIndex; rowIndex += 1) {
    const fileId = input.rows[rowIndex]?.fileId;
    if (typeof fileId === "string") visibleFileIds.add(fileId);
  }
  const selectedRows: NativeReviewDiffLineRow[] = [];

  for (
    let rowIndex = startIndex;
    rowIndex <= endIndex && selectedRows.length < maxRows;
    rowIndex += 1
  ) {
    const row = input.rows[rowIndex];
    if (
      row &&
      isHighlightableLineRow(row) &&
      visibleFileIds.has(row.fileId) &&
      !input.collapsedFileIds?.has(row.fileId) &&
      !input.alreadyHighlightedRowIds?.has(row.id) &&
      fileMap.has(row.fileId)
    ) {
      selectedRows.push(row);
    }
  }

  const tokensByRowId: Record<string, ReadonlyArray<NativeReviewDiffToken>> = {};
  // Each run of consecutive lines is tokenized on its own.
  const selectedRowIds = new Set(selectedRows.map((row) => row.id));
  const sourceSegments = getSourceSegments(input.rows);
  const selectedSegments = new Map<
    SourceSegment,
    { firstSelected: number; lastSelected: number }
  >();
  for (const row of selectedRows) {
    const source = sourceSegments.get(row.id);
    if (!source) continue;
    const selection = selectedSegments.get(source.segment);
    if (selection) selection.lastSelected = source.index;
    else
      selectedSegments.set(source.segment, {
        firstSelected: source.index,
        lastSelected: source.index,
      });
  }
  for (const [segment, { firstSelected, lastSelected }] of selectedSegments) {
    const file = fileMap.get(segment.fileId);
    if (!file) continue;
    const cacheKey = getTokenCacheKey(segment);
    const cacheHit = tokenCache.get(cacheKey)?.language === file.language;
    const tokens = getCachedTokens(cacheKey, segment, file.language);
    traceDiffHighlight("tokenized", {
      request,
      cacheHit,
      retainedBytes: tokens.byteLength,
      lines: tokens.lineCount,
    });
    for (let index = firstSelected; index <= lastSelected; index += 1) {
      const row = segment.rows[index]!;
      if (selectedRowIds.has(row.id) && displaySide(row) === segment.side) {
        tokensByRowId[row.id] =
          tokens.highlightLine(index, input.scheme) ?? makePlainTokenFallback(row);
      }
    }
  }

  traceDiffHighlight("highlight-result", {
    request,
    selected: selectedRows.length,
    delivered: Object.keys(tokensByRowId).length,
    colored: Object.values(tokensByRowId).filter((tokens) =>
      tokens.some((token) => token.color !== null),
    ).length,
  });
  return {
    tokensByRowId,
    rowCount: selectedRows.length,
    durationMs: Math.round(performance.now() - startedAt),
  };
}
