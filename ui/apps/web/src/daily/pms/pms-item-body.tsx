import { CheckCheckIcon, ClockIcon, CopyIcon, ExternalLinkIcon, PlayIcon } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import { Button } from "~/components/ui/button";
import { SharedTooltipTrigger } from "~/components/ui/shared-tooltip";
import { Spinner } from "~/components/ui/spinner";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import { openUrl } from "../open-url";
import { toast } from "../toast";
import { pms } from "./pms-api";
import { PmsFieldForm, pmsFieldsFilled } from "./pms-field-form";
import { PmsFinishPanel } from "./pms-finish-panel";
import { PmsLogTimeForm } from "./pms-log-time-form";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import { PmsStatusRail } from "./pms-status-rail";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { PmsTakePanel } from "./pms-take-panel";
import { PmsTaskDetailBody } from "./pms-task-detail-body";
import { pmsText } from "./pms-text";
import { PmsTicketQuickEdit, type PmsTicketDraft } from "./pms-ticket-quick-edit";
import {
  PMS_TICKET_EDIT_FIELDS,
  type PmsFormField,
  type PmsItem,
  type PmsItemDetail,
  type PmsTicketSaveResult,
} from "./pms-types";
import { pmsAgentPrompt } from "./pms-workspace-link";

type PmsItemRef = Pick<
  PmsItem,
  "kind" | "id" | "number" | "title" | "status" | "projectLabel" | "url" | "hours"
>;

type Panel = "none" | "take" | "finish" | "log";

function IconAction({
  label,
  disabled,
  onClick,
  children,
}: {
  label: string;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <SharedTooltipTrigger
      label={label}
      side="bottom"
      render={
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={label}
          disabled={disabled}
          onClick={onClick}
        />
      }
    >
      {children}
    </SharedTooltipTrigger>
  );
}

function copyPrompt(detail: PmsItemDetail): void {
  pms
    .agentSetup()
    .then(({ command }) => writeTextToClipboard(pmsAgentPrompt(detail, command)))
    .then(() => toast.success(pmsText("Agent prompt copied")))
    .catch((err: unknown) => toast.error(pmsErrorText(err)));
}

export function PmsItemBody({ item, onChanged }: { item: PmsItemRef; onChanged: () => void }) {
  const [detail, setDetail] = useState<PmsItemDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [panel, setPanel] = useState<Panel>("none");
  const [draft, setDraft] = useState<PmsTicketDraft | null>(null);
  const [draftStatus, setDraftStatus] = useState(item.status);
  const [saving, setSaving] = useState(false);
  // Fields PMS requires before it accepts the pending save.
  const [missing, setMissing] = useState<PmsFormField[] | null>(null);
  const [missingValues, setMissingValues] = useState<Record<string, string>>({});
  const statusOptions = usePmsStore((s) => s.statusOptions[item.kind]);
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);

  const show = (next: PmsItemDetail): void => {
    setDetail(next);
    setDraft(next.ticket ? { ...next.ticket.values } : null);
    setDraftStatus(next.status);
    setMissing(null);
    setMissingValues({});
  };
  const changed = (next: PmsItemDetail): void => {
    show(next);
    onChanged();
  };
  const toggle = (next: Panel): void => setPanel((current) => (current === next ? "none" : next));

  useEffect(() => {
    let cancelled = false;
    void loadStatusOptions(item.kind).catch(() => undefined);
    pms
      .getItem({ kind: item.kind, id: item.id })
      .then((next) => !cancelled && show(next))
      .catch((err: unknown) => !cancelled && setError(pmsErrorText(err)));
    return () => {
      cancelled = true;
    };
  }, [item.kind, item.id, loadStatusOptions]);

  const changedFields =
    detail?.ticket && draft
      ? Object.fromEntries(
          PMS_TICKET_EDIT_FIELDS.filter(
            (field) => draft[field] !== detail.ticket?.values[field],
          ).map((field) => [field, draft[field]]),
        )
      : {};
  // A required field the form above also has is one value, whichever of the two fills it.
  const required = { ...missingValues, ...draft };
  const fillRequired = (values: Record<string, string>): void => {
    if (!draft) return;
    const next = { ...draft };
    for (const field of PMS_TICKET_EDIT_FIELDS) next[field] = values[field] ?? next[field];
    setDraft(next);
    setMissingValues(
      Object.fromEntries(Object.entries(values).filter(([field]) => !(field in next))),
    );
  };
  const statusChanged = detail !== null && draftStatus !== detail.status;
  const dirty = statusChanged || Object.keys(changedFields).length > 0;

  const finishSave = (save: Promise<PmsTicketSaveResult>): void => {
    setSaving(true);
    save
      .then((result) => {
        if (result.needs === "fields") {
          setMissing(result.fields);
          return;
        }
        changed(result.detail);
        toast.success(pmsText("Saved to PMS"));
      })
      .catch((err: unknown) =>
        toast.error(pmsText("Not saved"), {
          description: pmsErrorText(err),
        }),
      )
      .finally(() => setSaving(false));
  };

  const saveTicket = (): void => {
    finishSave(
      pms.saveTicket({
        ticketId: item.id,
        status: statusChanged ? draftStatus : null,
        fields: { ...changedFields, ...missingValues },
      }),
    );
  };

  const shown = detail ?? item;
  const categoryLabel =
    detail?.ticket?.options.ticketcategories?.find((option) => option.value === detail.category)
      ?.label ?? detail?.category;

  const meta = [
    shown.number,
    shown.projectLabel,
    categoryLabel,
    detail?.createdTime?.slice(0, 10),
    pmsText("{{hours}}h logged", { hours: shown.hours }),
  ].filter(Boolean);

  return (
    <div className="@container flex h-full min-h-0 flex-col overflow-hidden">
      <div className="flex shrink-0 flex-col gap-3 border-b px-5 pt-4 pb-3">
        {/* Room for the dialog's close button. */}
        <div className="min-w-0 in-data-[slot=dialog-popup]:pe-10">
          <h2 className="text-base leading-snug font-semibold break-words text-foreground select-text">
            {shown.title}
          </h2>
          <p className="mt-1 flex items-center gap-2 text-xs text-muted-foreground tabular-nums">
            <span className="min-w-0 break-words">{meta.join(" · ")}</span>
            {!detail && !error ? <Spinner size="xs" /> : null}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Button size="sm" disabled={!detail} onClick={() => toggle("take")}>
            <PlayIcon />
            {pmsText("Start")}
          </Button>
          {item.kind === "ticket" ? (
            <Button
              variant="outline"
              size="sm"
              data-pressed={panel === "finish" ? "" : undefined}
              disabled={!detail}
              onClick={() => toggle("finish")}
            >
              <CheckCheckIcon />
              {pmsText("Finish")}
            </Button>
          ) : null}
          <Button
            variant="outline"
            size="sm"
            data-pressed={panel === "log" ? "" : undefined}
            disabled={!detail}
            onClick={() => toggle("log")}
          >
            <ClockIcon />
            {pmsText("Log time")}
          </Button>
          <div className="ms-auto flex items-center gap-0.5">
            <IconAction
              label={pmsText("Copy agent prompt")}
              disabled={!detail}
              onClick={() => detail && copyPrompt(detail)}
            >
              <CopyIcon />
            </IconAction>
            <IconAction label={pmsText("Open in PMS")} onClick={() => openUrl(shown.url)}>
              <ExternalLinkIcon />
            </IconAction>
          </div>
        </div>
        {detail && panel !== "none" ? (
          <div className="max-h-[50vh] overflow-y-auto rounded-xl border border-border/60 bg-card/40 p-4 text-sm">
            {panel === "take" ? (
              <PmsTakePanel detail={detail} onTaken={changed} onClose={() => setPanel("none")} />
            ) : panel === "finish" ? (
              <PmsFinishPanel
                detail={detail}
                onFinished={changed}
                onClose={() => setPanel("none")}
              />
            ) : (
              <PmsLogTimeForm
                item={detail}
                onDone={() => {
                  setPanel("none");
                  onChanged();
                }}
              />
            )}
          </div>
        ) : null}
      </div>

      {error ? (
        <p className="px-5 py-4 text-sm break-words text-destructive-foreground">{error}</p>
      ) : null}

      {detail?.ticket && draft ? (
        <div className="flex min-h-0 flex-1">
          <PmsStatusRail
            current={detail.status}
            selected={draftStatus}
            allowed={detail.nextStatuses}
            options={statusOptions ?? []}
            steps={detail.ticket.steps}
            disabled={saving}
            onSelect={setDraftStatus}
          />
          <div className="@container min-h-0 flex-1 overflow-y-auto px-5 py-5">
            {/* The rail needs width the right panel does not have. */}
            <div className="mb-5 @2xl:hidden">
              <PmsPicker
                value={draftStatus}
                onChange={setDraftStatus}
                disabled={saving}
                ariaLabel={pmsText("Change status")}
                className="w-full"
                options={pmsStatusPicks(
                  [detail.status, ...detail.nextStatuses.map((option) => option.value)],
                  [...(statusOptions ?? []), ...detail.nextStatuses],
                )}
              />
            </div>
            <PmsTicketQuickEdit
              detail={detail}
              ticket={detail.ticket}
              draft={draft}
              disabled={saving}
              onChange={(field, value) => setDraft({ ...draft, [field]: value })}
            />
          </div>
        </div>
      ) : detail ? (
        <PmsTaskDetailBody detail={detail} options={statusOptions} onChanged={changed} />
      ) : null}

      {detail?.ticket && (dirty || missing) ? (
        <div className="shrink-0 border-t bg-muted/72 px-5 py-3 text-sm">
          {missing ? (
            <div className="mb-3 max-h-[45vh] overflow-y-auto">
              <PmsFieldForm fields={missing} values={required} onChange={fillRequired} />
            </div>
          ) : null}
          <div className="flex items-center justify-end gap-2">
            <Button variant="outline" size="sm" disabled={saving} onClick={() => show(detail)}>
              {pmsText("Cancel")}
            </Button>
            <Button
              size="sm"
              disabled={saving || (missing !== null && !pmsFieldsFilled(missing, required))}
              onClick={saveTicket}
            >
              {saving ? <Spinner /> : null}
              {pmsText("Save")}
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
