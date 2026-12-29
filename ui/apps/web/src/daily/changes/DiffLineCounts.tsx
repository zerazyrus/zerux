import { part, plural, useGT } from "gt-react";

/** Lines added and removed; nothing when there are none. */
export function DiffLineCounts({
  added = 0,
  removed = 0,
  className,
}: {
  added?: number | undefined;
  removed?: number | undefined;
  className: string;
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
    <span className={className}>
      <span aria-hidden="true" className="inline-flex items-center gap-1 whitespace-nowrap">
        {added > 0 ? <span style={{ color: "var(--git-decoration-added)" }}>+{added}</span> : null}
        {removed > 0 ? (
          <span style={{ color: "var(--git-decoration-deleted)" }}>-{removed}</span>
        ) : null}
      </span>
      <span className="sr-only">{spoken.filter(Boolean).join(", ")}</span>
    </span>
  );
}
