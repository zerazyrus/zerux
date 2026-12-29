import { openUrl } from "../open-url";
import { useCallback, useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import {
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  Sparkles,
  TriangleAlertIcon,
  X,
} from "lucide-react";
import { toast } from "../toast";
import { pmsText } from "./pms-text";
import { Alert, AlertAction, AlertDescription } from "~/components/ui/alert";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Textarea } from "~/components/ui/textarea";
import { ToggleGroup, Toggle } from "~/components/ui/toggle-group";
import { Spinner } from "~/components/ui/spinner";

import { PmsPicker } from "./pms-picker";
import type { PmsReportPreview, PmsReportType } from "./pms-types";
import { PMS_DAY_HOURS, PmsReportSummary } from "./pms-report-summary";
import { pmsErrorText, pmsFormatHours, pmsToday, usePmsStore } from "./pms-store";

const RECIPIENTS_KEY = "zerux:pms:reportRecipients";
const EXCLUDED_MANAGERS_KEY = "zerux:pms:reportExcludedManagers";

function readIds(key: string): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((id) => typeof id === "string") : [];
  } catch {
    return [];
  }
}

function shiftDate(date: string, days: number): string {
  const next = new Date(`${date}T00:00:00`);
  next.setDate(next.getDate() + days);
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${next.getFullYear()}-${pad(next.getMonth() + 1)}-${pad(next.getDate())}`;
}

/** `/pms bc` and `/pms bc tuần`: the period's logged time, a description to edit, then file it. */
export function PmsReportView() {
  const users = usePmsStore((s) => s.users);
  const loadUsers = usePmsStore((s) => s.loadUsers);
  const myId = usePmsStore((s) => (s.status?.state === "connected" ? s.status.userId : ""));
  const [type, setType] = useState<PmsReportType>("day");
  const [date, setDate] = useState(pmsToday);
  const [preview, setPreview] = useState<PmsReportPreview | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [notes, setNotes] = useState("");
  const [writing, setWriting] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [recipients, setRecipients] = useState<string[]>(() => readIds(RECIPIENTS_KEY));
  const [excludedManagers, setExcludedManagers] = useState<string[]>(() =>
    readIds(EXCLUDED_MANAGERS_KEY),
  );
  const latest = useRef(0);

  useEffect(() => {
    void loadUsers().catch(() => undefined);
  }, [loadUsers]);

  const load = useCallback(async (): Promise<void> => {
    const request = ++latest.current;
    setLoading(true);
    setError(null);
    const attempt = async () => {
      try {
        const next = await pms.reportPreview({ type, date });
        if (request === latest.current) {
          setPreview(next);
          setName(next.name);
          setDescription(next.description);
        }
      } catch (err) {
        if (request === latest.current) {
          setError(pmsErrorText(err));
          setPreview(null);
        }
      }
    };
    await attempt();
    if (request === latest.current) {
      setLoading(false);
    }
  }, [type, date]);

  useEffect(() => {
    void load();
  }, [load]);

  const saveRecipients = (next: string[]): void => {
    localStorage.setItem(RECIPIENTS_KEY, JSON.stringify(next));
    setRecipients(next);
  };

  const saveExcludedManagers = (next: string[]): void => {
    localStorage.setItem(EXCLUDED_MANAGERS_KEY, JSON.stringify(next));
    setExcludedManagers(next);
  };

  const write = async (): Promise<void> => {
    setWriting(true);
    const attempt = async () => {
      try {
        const result = await pms.writeReport({ type, date, notes });
        if (result.success) {
          setDescription(result.description);
        } else if (!result.canceled) {
          toast.error(result.error);
        }
      } catch (err) {
        toast.error(pmsErrorText(err));
      }
    };
    await attempt();
    setWriting(false);
  };

  const submit = async (draft: boolean): Promise<void> => {
    setSubmitting(true);
    const attempt = async () => {
      try {
        const result = await pms.submitReport({
          type,
          date,
          name,
          description,
          recipientIds: recipients,
          excludedManagerIds: excludedManagers,
          draft,
        });
        toast.success(
          draft ? pmsText("Report saved as draft") : pmsText("Report submitted"),
          result.url
            ? {
                action: {
                  label: pmsText("Open in PMS"),
                  onClick: () => openUrl(result.url ?? ""),
                },
              }
            : undefined,
        );
        await load();
      } catch (err) {
        toast.error(pmsErrorText(err));
      }
    };
    await attempt();
    setSubmitting(false);
  };

  const short = !!preview && preview.type === "day" && preview.totalHours < PMS_DAY_HOURS;
  const extraRecipients = recipients.filter((id) => !preview?.managerIds.includes(id));
  const activeManagers = (preview?.managerIds ?? []).filter((id) => !excludedManagers.includes(id));
  const filed = (preview?.existing.length ?? 0) > 0;
  const canSubmit =
    !!preview &&
    preview.entries.length > 0 &&
    !filed &&
    !!name.trim() &&
    !!description.trim() &&
    !loading &&
    !writing &&
    !submitting;
  const period = preview
    ? preview.type === "day"
      ? preview.start.split("-").toReversed().join("/")
      : pmsText("Week {{week}} · {{start}} – {{end}}", {
          week: preview.week,
          start: preview.start.split("-").toReversed().slice(0, 2).join("/"),
          end: preview.end.split("-").toReversed().slice(0, 2).join("/"),
        })
    : "";

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b border-border/60 px-5 py-2.5 sm:px-6">
        <ToggleGroup
          value={[type]}
          onValueChange={([next]) => next && setType(next as PmsReportType)}
        >
          <Toggle value="day">{pmsText("Daily")}</Toggle>
          <Toggle value="week">{pmsText("Weekly")}</Toggle>
        </ToggleGroup>
        <div className="flex items-center gap-1">
          <Button
            variant="ghost-muted"
            size="icon-sm"
            aria-label={pmsText("Previous period")}
            onClick={() => setDate(shiftDate(date, type === "day" ? -1 : -7))}
          >
            <ChevronLeft />
          </Button>
          <Input
            type="date"
            size="sm"
            value={date}
            onChange={(event) => event.target.value && setDate(event.target.value)}
            className="w-36"
            aria-label={pmsText("Date")}
          />
          <Button
            variant="ghost-muted"
            size="icon-sm"
            aria-label={pmsText("Next period")}
            onClick={() => setDate(shiftDate(date, type === "day" ? 1 : 7))}
          >
            <ChevronRight />
          </Button>
        </div>
        <span className="text-xs text-muted-foreground tabular-nums">{period}</span>
        {preview ? (
          <Badge
            size="lg"
            variant={short ? "warning" : "secondary"}
            className="ml-auto tabular-nums"
          >
            {pmsText("Logged {{hours}}", {
              hours: pmsFormatHours(preview.totalHours),
            })}
          </Badge>
        ) : null}
      </div>
      {loading && !preview ? (
        <div className="flex flex-1 items-center justify-center">
          <Spinner size="md" tone="muted" />
        </div>
      ) : error ? (
        <p className="px-5 py-4 text-sm break-words text-destructive-foreground sm:px-6">{error}</p>
      ) : preview && preview.entries.length === 0 ? (
        <p className="flex flex-1 items-center justify-center p-6 text-center text-sm text-muted-foreground">
          {pmsText("No time logged in this period.")}
        </p>
      ) : preview ? (
        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-y-auto lg:grid-cols-[minmax(0,1fr)_minmax(0,1.1fr)] lg:overflow-hidden">
          <div className="border-border/60 px-5 py-5 sm:px-6 lg:min-h-0 lg:overflow-y-auto lg:border-r">
            <PmsReportSummary preview={preview} />
          </div>
          <div className="flex flex-col lg:min-h-0">
            <div className="flex flex-1 flex-col gap-5 px-5 py-5 sm:px-6 lg:min-h-0 lg:overflow-y-auto">
              {preview.existing.map((report) => (
                <Alert key={report.id} size="compact" role="note">
                  <AlertDescription>
                    {pmsText("Already filed: {{number}} ({{status}})", {
                      number: report.number,
                      status: report.status,
                    })}
                  </AlertDescription>
                  <AlertAction>
                    <Button variant="ghost" size="xs" onClick={() => openUrl(report.url)}>
                      <ExternalLink />
                      {pmsText("Open in PMS")}
                    </Button>
                  </AlertAction>
                </Alert>
              ))}
              {short ? (
                <Alert variant="warning" size="compact" role="note">
                  <TriangleAlertIcon />
                  <AlertDescription>
                    {pmsText(
                      "{{missing}} short of 7h30. Log the missing time first, or submit anyway.",
                      { missing: pmsFormatHours(PMS_DAY_HOURS - preview.totalHours) },
                    )}
                  </AlertDescription>
                </Alert>
              ) : null}
              <label className="flex flex-col gap-1.5">
                <span className="text-sm font-medium text-foreground">{pmsText("Title")}</span>
                <Input value={name} onChange={(event) => setName(event.target.value)} />
              </label>
              <div className="flex flex-col gap-2">
                <label className="flex flex-col gap-1.5">
                  <span className="text-sm font-medium text-foreground">
                    {pmsText("Description")}
                  </span>
                  <Textarea
                    value={description}
                    onChange={(event) => setDescription(event.target.value)}
                    disabled={writing}
                    rows={14}
                    className="font-mono"
                  />
                </label>
                <div className="flex items-center gap-2">
                  <Input
                    value={notes}
                    onChange={(event) => setNotes(event.target.value)}
                    placeholder={pmsText(
                      "Notes for AI (optional), e.g. next week: finish the Kova import",
                    )}
                    className="min-w-0 flex-1"
                    disabled={writing}
                  />
                  {writing ? (
                    <Button variant="outline" onClick={() => void pms.cancelWriteReport()}>
                      <Spinner />
                      {pmsText("Cancel")}
                    </Button>
                  ) : (
                    <Button variant="outline" onClick={() => void write()}>
                      <Sparkles />
                      {pmsText("Rewrite with AI")}
                    </Button>
                  )}
                </div>
              </div>
              <div className="flex flex-col gap-1.5">
                <span className="text-sm font-medium text-foreground">
                  {pmsText("Recipients (besides you)")}
                </span>
                <div className="flex flex-wrap items-center gap-1.5">
                  {activeManagers.map((id) => (
                    <Badge
                      key={id}
                      size="lg"
                      variant="secondary"
                      title={pmsText("Your manager in PMS, added to every report by default")}
                    >
                      {users?.find((user) => user.id === id)?.name ?? `#${id}`}
                      <span className="text-xs font-normal text-muted-foreground">
                        {pmsText("Manager")}
                      </span>
                      <Button
                        variant="ghost-muted"
                        size="icon-tiny"
                        aria-label={pmsText("Remove")}
                        onClick={() => saveExcludedManagers([...excludedManagers, id])}
                      >
                        <X />
                      </Button>
                    </Badge>
                  ))}
                  {extraRecipients.map((id) => (
                    <Badge key={id} size="lg" variant="secondary">
                      {users?.find((user) => user.id === id)?.name ?? `#${id}`}
                      <Button
                        variant="ghost-muted"
                        size="icon-tiny"
                        aria-label={pmsText("Remove")}
                        onClick={() => saveRecipients(recipients.filter((entry) => entry !== id))}
                      >
                        <X />
                      </Button>
                    </Badge>
                  ))}
                  <PmsPicker
                    value=""
                    onChange={(id) =>
                      preview.managerIds.includes(id)
                        ? saveExcludedManagers(excludedManagers.filter((entry) => entry !== id))
                        : saveRecipients([...recipients, id])
                    }
                    disabled={!users}
                    placeholder={pmsText("Add recipient")}
                    className="w-44"
                    options={(users ?? [])
                      .filter(
                        (user) =>
                          user.id !== myId &&
                          !recipients.includes(user.id) &&
                          !activeManagers.includes(user.id),
                      )
                      .map((user) => ({ value: user.id, label: user.name }))}
                  />
                </div>
              </div>
            </div>
            <div className="flex shrink-0 justify-end gap-2 border-t border-border/60 px-5 py-3 sm:px-6">
              <Button variant="outline" disabled={!canSubmit} onClick={() => void submit(true)}>
                {pmsText("Save draft")}
              </Button>
              <Button disabled={!canSubmit} onClick={() => void submit(false)}>
                {submitting ? <Spinner /> : null}
                {short ? pmsText("Submit anyway") : pmsText("Submit report")}
              </Button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
