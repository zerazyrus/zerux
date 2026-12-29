import { part, plural, useGT } from "gt-react";

/** Lines added and removed; nothing when there are none. */
export function DiffLineCounts({
  added = 0,
  removed = 0,
}: {
  added?: number | undefined;
  removed?: number | undefined;
}) {
  const gt = useGT();
  if (added === 0 && removed === 0) return null;
  const spoken = [
    added > 0
      ? gt`${plural({ added }, { one: part`${{ added }} line added`, other: part`${{ added }} lines added` })}`
      : null,
    removed > 0
      ? gt`${plural({ removed }, { one: part`${{ removed }} line deleted`, other: part`${{ removed }} lines deleted` })}`
      : null,
  ];
  return (
    <span className="shrink-0 text-xs tabular-nums">
      <span aria-hidden="true" className="inline-flex items-center gap-1 whitespace-nowrap">
        {added > 0 ? <span className="text-diff-addition-foreground">+{added}</span> : null}
        {removed > 0 ? <span className="text-diff-deletion-foreground">-{removed}</span> : null}
      </span>
      <span className="sr-only">{spoken.filter(Boolean).join(", ")}</span>
    </span>
  );
}
