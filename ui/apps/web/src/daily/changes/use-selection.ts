import { useEffect, useState, type MouseEvent, type RefObject } from "react";

import { isMacPlatform } from "~/lib/utils";
import { entryKey, type ChangeEntry } from "./change-entries";

const NONE: ReadonlySet<string> = new Set();

/** Picking several files: Shift extends, Cmd/Ctrl toggles, a plain click opens the file. */
export function useSelection({
  entries,
  containerRef,
  onOpen,
}: {
  /** The files on screen, from top to bottom. */
  entries: readonly ChangeEntry[];
  containerRef: RefObject<HTMLElement | null>;
  onOpen: (entry: ChangeEntry) => void;
}) {
  const [keys, setKeys] = useState(NONE);
  const [anchor, setAnchor] = useState<string | null>(null);
  // A file that went away is no longer selected, even though its key is still held.
  const selected = keys.size === 0 ? [] : entries.filter((entry) => keys.has(entryKey(entry)));
  const active = keys.size > 0;

  const clear = () => {
    setKeys(NONE);
    setAnchor(null);
  };

  useEffect(() => {
    if (!active) return;
    const drop = () => {
      setKeys(NONE);
      setAnchor(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      drop();
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.target instanceof Node && !containerRef.current?.contains(event.target)) drop();
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [active, containerRef]);

  const click = (event: MouseEvent, entry: ChangeEntry) => {
    const key = entryKey(entry);
    if (event.shiftKey) {
      const from = entries.findIndex((other) => entryKey(other) === anchor);
      const to = entries.findIndex((other) => entryKey(other) === key);
      if (from !== -1 && to !== -1) {
        setKeys(new Set(entries.slice(Math.min(from, to), Math.max(from, to) + 1).map(entryKey)));
        return;
      }
    } else if (isMacPlatform(navigator.platform) ? event.metaKey : event.ctrlKey) {
      const next = new Set(selected.map(entryKey));
      if (!next.delete(key)) {
        next.add(key);
        setAnchor(key);
      }
      setKeys(next);
      return;
    }
    setKeys(NONE);
    setAnchor(key);
    onOpen(entry);
  };

  const rightClick = (entry: ChangeEntry) => {
    const key = entryKey(entry);
    if (keys.has(key)) return;
    setKeys(new Set([key]));
    setAnchor(key);
  };

  return { selected, isSelected: (key: string) => keys.has(key), click, rightClick, clear };
}
