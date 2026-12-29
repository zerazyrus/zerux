import { parseDiffFromFile } from "@pierre/diffs";
import { useGT } from "gt-react";
import { Columns2Icon, Rows2Icon } from "lucide-react";
import { useEffect, useEffectEvent, useState, type ReactNode } from "react";

import { StyledDiffCodeView } from "~/components/diffs/StyledDiffCodeView";
import { useTheme } from "~/hooks/useTheme";
import { resolveDiffThemeName } from "~/lib/diffRendering";
import { PREFERRED_HIGHLIGHTER } from "~/lib/syntaxHighlighting";
import { failureText } from "./call";
import { Button } from "./ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "./ui/overlays";

/** Two versions of a file; null where the file does not exist. */
export interface CompareVersions {
  readonly before: string | null;
  readonly after: string | null;
}

export interface CompareTarget {
  /** The file, whose ending picks the highlighting. */
  readonly path: string;
  /** What is compared with what, such as "HEAD ↔ Staged". */
  readonly sides: string;
  /** Changes when the versions have to be read again. */
  readonly key: string;
  readonly load: () => Promise<CompareVersions>;
  readonly actions?: ReactNode;
}

type Loaded =
  | { readonly key: string; readonly versions: CompareVersions }
  | { readonly key: string; readonly error: string };

/** A file's two versions, side by side or in one column. */
export function CompareView({
  target,
  layout,
}: {
  target: CompareTarget;
  layout: "split" | "unified";
}) {
  const gt = useGT();
  const { resolvedTheme } = useTheme();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const { key, path } = target;
  const load = useEffectEvent(target.load);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the versions from the server when another comparison is shown
  useEffect(() => {
    let current = true;
    load().then(
      (versions) => current && setLoaded({ key, versions }),
      (error: unknown) => current && setLoaded({ key, error: failureText(error) }),
    );
    return () => {
      current = false;
    };
  }, [key]);

  const note = (text: string) => (
    <p className="flex h-full items-center justify-center p-6 text-center text-sm text-muted-foreground">
      {text}
    </p>
  );
  if (loaded?.key !== key) return note(gt`Loading…`);
  if ("error" in loaded) return note(loaded.error);
  const { before, after } = loaded.versions;
  if (before === after) return note(gt`No changes.`);
  const fileDiff = parseDiffFromFile(
    { name: path, contents: before ?? "" },
    { name: path, contents: after ?? "" },
  );
  return (
    <StyledDiffCodeView
      key={key}
      className="h-full min-h-0 flex-1 overflow-auto"
      items={[{ type: "diff", id: key, fileDiff }]}
      options={{
        diffStyle: layout,
        lineDiffType: "word",
        overflow: "scroll",
        theme: resolveDiffThemeName(resolvedTheme),
        themeType: resolvedTheme,
        preferredHighlighter: PREFERRED_HIGHLIGHTER,
        disableFileHeader: true,
      }}
    />
  );
}

const LAYOUT_KEY = "zerux:compare-layout";

/** The comparison over the whole window, opened from a list of files. */
export function CompareDialog({
  target,
  onClose,
}: {
  target: CompareTarget | null;
  onClose: () => void;
}) {
  const gt = useGT();
  const [layout, setLayout] = useState<"split" | "unified">(() =>
    localStorage.getItem(LAYOUT_KEY) === "unified" ? "unified" : "split",
  );
  const next = layout === "split" ? "unified" : "split";
  const label = next === "split" ? gt`Side by side` : gt`One column`;
  return (
    <Dialog open={target !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex h-[calc(100vh-4rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(96vw,1600px)]">
        <div className="flex items-center gap-3 border-b border-border py-2 pr-12 pl-4">
          <DialogTitle className="min-w-0 truncate font-mono text-xs font-medium">
            {target?.path}
          </DialogTitle>
          <DialogDescription className="shrink-0 text-xs">{target?.sides}</DialogDescription>
          <div className="ml-auto flex items-center gap-1">
            {target?.actions}
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={label}
              title={label}
              onClick={() => {
                localStorage.setItem(LAYOUT_KEY, next);
                setLayout(next);
              }}
            >
              {next === "split" ? <Columns2Icon /> : <Rows2Icon />}
            </Button>
          </div>
        </div>
        <div className="flex min-h-0 flex-1 flex-col">
          {target ? <CompareView target={target} layout={layout} /> : null}
        </div>
      </DialogContent>
    </Dialog>
  );
}
