import { SearchIcon } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { Button } from "~/components/ui/button";
import { InputGroup, InputGroupAddon, InputGroupInput } from "~/components/ui/input-group";
import { Spinner } from "~/components/ui/spinner";
import { pms } from "./pms-api";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { pmsText } from "./pms-text";
import type { PmsItem, PmsItemKind } from "./pms-types";

const ALL_STATUSES = "__all__";
/** The daily views of the `/pms` skill: what is waiting for me, what I am on. */
const DEFAULT_STATUS: Record<PmsItemKind, string> = { ticket: "Assigned", task: "In Progress" };

function PmsItemRow({ item, onOpen }: { item: PmsItem; onOpen: (item: PmsItem) => void }) {
  const options = usePmsStore((s) => s.statusOptions[item.kind]);
  return (
    <button
      type="button"
      className="flex w-full cursor-pointer items-center gap-3 px-4 py-2.5 text-left outline-none hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
      onClick={() => onOpen(item)}
    >
      <span className="min-w-0 flex-1">
        <span className="line-clamp-2 text-sm font-medium text-foreground">{item.title}</span>
        <span className="mt-0.5 block truncate text-xs text-muted-foreground">
          {[item.number, item.projectLabel].filter(Boolean).join(" · ")}
        </span>
      </span>
      <PmsStatusBadge status={item.status} options={options} />
    </button>
  );
}

/** Every ticket or task the user owns, searched and filtered by status. */
export function PmsRecordList({
  kind,
  onOpen,
  reloadKey,
}: {
  kind: PmsItemKind;
  onOpen: (item: PmsItem) => void;
  reloadKey: number;
}) {
  const [status, setStatus] = useState<Record<PmsItemKind, string>>(DEFAULT_STATUS);
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<PmsItem[]>([]);
  const [total, setTotal] = useState(0);
  const [nextOffset, setNextOffset] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const options = usePmsStore((s) => s.statusOptions[kind]);
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  const viewAs = usePmsStore((s) => s.viewAs);

  useEffect(() => {
    void loadStatusOptions(kind).catch(() => undefined);
  }, [kind, loadStatusOptions]);

  useEffect(() => {
    const timer = setTimeout(() => setQuery(search), 300);
    return () => clearTimeout(timer);
  }, [search]);

  const statusFilter = status[kind] === ALL_STATUSES ? null : status[kind];
  const latestRequest = useRef(0);

  const load = async (offset: number): Promise<void> => {
    // A filter change while a request is in flight must not let the older result win.
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    const attempt = async () => {
      try {
        const result = await pms.list({
          kind,
          status: statusFilter,
          search: query,
          offset,
          ownerId: viewAs || undefined,
        });
        if (request !== latestRequest.current) {
          return;
        }
        setItems((current) => (offset === 0 ? result.items : [...current, ...result.items]));
        setTotal(result.total);
        setNextOffset(result.nextOffset);
      } catch (err) {
        if (request === latestRequest.current) {
          setError(pmsErrorText(err));
        }
      }
    };
    await attempt();
    if (request === latestRequest.current) {
      setLoading(false);
    }
  };

  const read = useEffectEvent(load);
  useEffect(() => {
    setItems([]);
    void read(0);
  }, [kind, statusFilter, query, viewAs, reloadKey]);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-2 px-5 pt-4 sm:px-6">
        <InputGroup className="min-w-0 flex-1">
          <InputGroupAddon>
            <SearchIcon />
          </InputGroupAddon>
          <InputGroupInput
            size="sm"
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={
              kind === "ticket" ? pmsText("Search title or #number") : pmsText("Search title")
            }
          />
        </InputGroup>
        <PmsPicker
          value={status[kind]}
          onChange={(value) => setStatus((current) => ({ ...current, [kind]: value }))}
          options={[
            { value: ALL_STATUSES, label: pmsText("All statuses") },
            ...pmsStatusPicks(
              options?.map((option) => option.value) ?? [DEFAULT_STATUS[kind]],
              options,
            ),
          ]}
          className="w-44 shrink-0"
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 pt-3 pb-8 sm:px-6">
        {items.length > 0 ? (
          <div className="overflow-hidden rounded-xl border border-border/60 bg-card/40 *:not-first:border-t *:not-first:border-border/50">
            {items.map((item) => (
              <PmsItemRow key={`${item.kind}-${item.id}`} item={item} onOpen={onOpen} />
            ))}
          </div>
        ) : null}
        {error ? (
          <p className="py-3 text-xs break-words text-destructive-foreground">{error}</p>
        ) : null}
        {!loading && !error && items.length === 0 ? (
          <p className="py-12 text-center text-sm text-muted-foreground">
            {pmsText("Nothing here.")}
          </p>
        ) : null}
        {loading ? (
          <div className="flex justify-center py-6">
            <Spinner size="md" tone="muted" />
          </div>
        ) : nextOffset !== null ? (
          <div className="flex justify-center pt-3">
            <Button variant="ghost-muted" size="sm" onClick={() => void load(nextOffset)}>
              {pmsText("Load more ({{shown}} of {{total}})", { shown: items.length, total })}
            </Button>
          </div>
        ) : null}
      </div>
    </div>
  );
}
