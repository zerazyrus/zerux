import { useEffect, useRef, useState, type RefObject } from "react";

import { isMacPlatform } from "~/lib/utils";
import { createGitGraphFindMatcher, type GitGraphFindOptions } from "./git-graph-find";
import type { GitGraphFindBarProps } from "./git-graph-find-bar";
import type { GitHistoryItem } from "./git-history-types";

export type GitGraphFind = {
  rootRef: RefObject<HTMLDivElement | null>;
  shortcutLabel: string;
  open: () => void;
  matchFor: (id: string) => "match" | "current" | undefined;
  bar: GitGraphFindBarProps | null;
};

/** Find over loaded commits, owned by the Git Graph tab: its shortcut, highlight and stepping. */
export function useGitGraphFind(
  items: readonly GitHistoryItem[],
  scrollRef: RefObject<HTMLDivElement | null>,
): GitGraphFind {
  const rootRef = useRef<HTMLDivElement>(null);
  const [isOpen, setIsOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [options, setOptions] = useState<GitGraphFindOptions>({
    caseSensitive: false,
    regex: false,
  });
  const [index, setIndex] = useState(0);
  // Bumped on every Find so a repeat shortcut refocuses and selects the query.
  const [focusToken, setFocusToken] = useState(0);
  const isMac = isMacPlatform(navigator.platform);
  const open = () => {
    setIsOpen(true);
    setFocusToken((token) => token + 1);
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const command = isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!command || event.shiftKey || event.altKey || event.key.toLowerCase() !== "f") return;
      if (!(event.target instanceof Node) || !rootRef.current?.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      setIsOpen(true);
      setFocusToken((token) => token + 1);
    };
    // In the capture phase, so the app's own Find does not open too.
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [isMac]);

  const matcher = isOpen ? createGitGraphFindMatcher(query, options) : null;
  const matches = typeof matcher === "function" ? items.filter(matcher).map((item) => item.id) : [];
  const matchedIds = new Set(matches);
  const currentIndex = matches.length > 0 ? Math.min(index, matches.length - 1) : 0;
  const currentId = matches[currentIndex] ?? null;

  useEffect(() => {
    if (currentId) {
      scrollRef.current
        ?.querySelector(`[data-commit-id="${currentId}"]`)
        ?.scrollIntoView({ block: "center" });
    }
  }, [currentId, scrollRef]);

  const step = (delta: number) => {
    if (matches.length > 0) setIndex((currentIndex + delta + matches.length) % matches.length);
  };

  return {
    rootRef,
    shortcutLabel: isMac ? "⌘F" : "Ctrl+F",
    open,
    matchFor: (id) => (id === currentId ? "current" : matchedIds.has(id) ? "match" : undefined),
    bar: isOpen
      ? {
          focusToken,
          query,
          options,
          matchCount: matches.length,
          currentIndex,
          invalid: matcher === "invalid",
          onQueryChange: (next) => {
            setQuery(next);
            setIndex(0);
          },
          onOptionsChange: (next) => {
            setOptions(next);
            setIndex(0);
          },
          onNext: () => step(1),
          onPrevious: () => step(-1),
          onClose: () => {
            setIsOpen(false);
            rootRef.current?.focus();
          },
        }
      : null,
  };
}
