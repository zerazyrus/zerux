import { useEffect, useState } from "react";

import { pms } from "./pms-api";
import { PmsPicker } from "./pms-picker";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { pmsText } from "./pms-text";
import type { PmsReferenceField, PmsTicketReference } from "./pms-types";

const SEARCH_DELAY_MS = 250;

/** What the ticket holds now, so its name shows before anything is loaded. */
export type PmsSavedRecord = { id: string; name: string | null };

function savedName(value: string, saved: PmsSavedRecord | undefined): string | undefined {
  if (!value) return undefined;
  return (saved?.id === value ? saved.name : null) ?? `#${value}`;
}

export function PmsUserPicker({
  value,
  saved,
  disabled,
  label,
  onChange,
}: {
  value: string;
  saved?: PmsSavedRecord;
  disabled?: boolean;
  label: string;
  onChange: (id: string) => void;
}) {
  const users = usePmsStore((s) => s.users);
  const loadUsers = usePmsStore((s) => s.loadUsers);
  const [error, setError] = useState<string | null>(null);
  const load = (): void => {
    setError(null);
    loadUsers().catch((err: unknown) => setError(pmsErrorText(err)));
  };
  return (
    <PmsPicker
      value={value}
      onChange={onChange}
      onClear={() => onChange("")}
      onOpen={load}
      options={(users ?? []).map((user) => ({ value: user.id, label: user.name }))}
      display={savedName(value, saved)}
      emptyText={error ?? (users ? undefined : pmsText("Loading…"))}
      disabled={disabled}
      ariaLabel={label}
      className="w-full"
    />
  );
}

/** Picks a PMS record (project, install, organization, contact), searched on the server. */
export function PmsReferencePicker({
  field,
  value,
  saved,
  disabled,
  label,
  onChange,
}: {
  field: PmsReferenceField;
  value: string;
  saved?: PmsSavedRecord;
  disabled?: boolean;
  label: string;
  onChange: (id: string) => void;
}) {
  const [picked, setPicked] = useState<PmsTicketReference | null>(null);
  const [query, setQuery] = useState<string | null>(null);
  const [records, setRecords] = useState<PmsTicketReference[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (query === null) return;
    let cancelled = false;
    const timer = setTimeout(
      () => {
        pms.ticketReferences({ field, search: query }).then(
          (next) => !cancelled && setRecords(next),
          (err: unknown) => !cancelled && setError(pmsErrorText(err)),
        );
      },
      query ? SEARCH_DELAY_MS : 0,
    );
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [field, query]);

  const search = (next: string): void => {
    setError(null);
    setRecords(null);
    setQuery(next);
  };
  return (
    <PmsPicker
      value={value}
      onChange={(id) => {
        setPicked(records?.find((record) => record.id === id) ?? null);
        onChange(id);
      }}
      onClear={() => onChange("")}
      onOpen={() => search("")}
      onClose={() => setQuery(null)}
      onSearch={search}
      options={(records ?? []).map((record) => ({
        value: record.id,
        label: record.name,
        node: record.detail ? (
          <span className="flex min-w-0 flex-col">
            <span className="truncate">{record.name}</span>
            <span className="truncate text-xs text-muted-foreground">{record.detail}</span>
          </span>
        ) : undefined,
      }))}
      display={picked && picked.id === value ? picked.name : savedName(value, saved)}
      emptyText={error ?? (records ? undefined : pmsText("Loading…"))}
      disabled={disabled}
      ariaLabel={label}
      className="w-full"
    />
  );
}
