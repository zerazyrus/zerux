import { useState } from "react";

/** The columns after the description, in their order. */
export const GIT_GRAPH_COLUMNS = ["date", "author", "commit"] as const;
export type GitGraphColumn = (typeof GIT_GRAPH_COLUMNS)[number];

const DEFAULT_WIDTH: Record<GitGraphColumn, number> = { date: 140, author: 140, commit: 80 };
const MIN_WIDTH = 48;
const MAX_WIDTH = 480;
/** The panel width from which a column shows on its own, so the description keeps room. */
const SHOWN_FROM: Record<GitGraphColumn, number> = { date: 420, author: 680, commit: 540 };

interface ColumnChoice {
  readonly width?: number | undefined;
  /** Absent until the user picks: the panel's width decides. */
  readonly shown?: boolean | undefined;
}
type ColumnChoices = Partial<Record<GitGraphColumn, ColumnChoice>>;

const STORAGE_KEY = "zerux:git-graph-columns";

function readChoices(): ColumnChoices {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return stored !== null && typeof stored === "object" ? stored : {};
  } catch {
    return {};
  }
}

export interface GitGraphColumns {
  readonly visible: readonly GitGraphColumn[];
  readonly gridTemplate: string;
  readonly widthOf: (column: GitGraphColumn) => number;
  readonly setWidth: (column: GitGraphColumn, width: number) => void;
  readonly toggle: (column: GitGraphColumn) => void;
  readonly reset: () => void;
}

export function useGitGraphColumns(panelWidth: number): GitGraphColumns {
  const [choices, setChoices] = useState(readChoices);
  const save = (next: ColumnChoices) => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    setChoices(next);
  };
  const widthOf = (column: GitGraphColumn) =>
    Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, choices[column]?.width ?? DEFAULT_WIDTH[column]));
  const visible = GIT_GRAPH_COLUMNS.filter(
    (column) => choices[column]?.shown ?? panelWidth >= SHOWN_FROM[column],
  );
  return {
    visible,
    gridTemplate: [
      "var(--git-graph-lanes) minmax(0,1fr)",
      ...visible.map((column) => `${widthOf(column)}px`),
    ].join(" "),
    widthOf,
    setWidth: (column, width) =>
      save({
        ...choices,
        [column]: { ...choices[column], width: Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, width)) },
      }),
    toggle: (column) =>
      save({ ...choices, [column]: { ...choices[column], shown: !visible.includes(column) } }),
    reset: () => save({}),
  };
}
