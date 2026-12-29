import { Spinner } from "~/components/ui/spinner";
import { useState } from "react";
import { pms } from "./pms-api";
import { toast } from "../toast";
import { pmsText } from "./pms-text";
import { PmsBlock, PmsField, PmsReadOnly, pmsSectionTitle } from "./pms-block";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import type { PmsItemDetail, PmsStatusOption } from "./pms-types";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsErrorText } from "./pms-store";

/** ProjectTask detail: status moves save at once, the rest is read-only. */
export function PmsTaskDetailBody({
  detail,
  options,
  onChanged,
}: {
  detail: PmsItemDetail;
  options: PmsStatusOption[] | undefined;
  onChanged: (next: PmsItemDetail) => void;
}) {
  const [saving, setSaving] = useState(false);
  const changeStatus = (status: string): void => {
    setSaving(true);
    pms
      .setStatus({ kind: "task", id: detail.id, status })
      .then(onChanged)
      .catch((err: unknown) =>
        toast.error(pmsText("Status not changed"), {
          description: pmsErrorText(err),
        }),
      )
      .finally(() => setSaving(false));
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-5 py-5 text-sm">
      <div className="flex items-center gap-2">
        {detail.nextStatuses.length > 0 ? (
          <PmsPicker
            value={detail.status}
            onChange={changeStatus}
            disabled={saving}
            ariaLabel={pmsText("Change status")}
            className="w-auto min-w-40"
            options={pmsStatusPicks(
              [detail.status, ...detail.nextStatuses.map((option) => option.value)],
              [...(options ?? []), ...detail.nextStatuses],
            ).map((pick, index) => (index === 0 ? { ...pick, disabled: true } : pick))}
          />
        ) : (
          <PmsStatusBadge status={detail.status} options={options} />
        )}
        {saving ? <Spinner size="md" tone="muted" /> : null}
      </div>
      <PmsBlock title={pmsText("Task")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          <PmsField as="div" label={pmsText("Type")}>
            <PmsReadOnly value={detail.category} />
          </PmsField>
          <PmsField as="div" label={pmsText("Priority")}>
            <PmsReadOnly value={detail.priority} />
          </PmsField>
          <PmsField as="div" label={pmsText("Project")}>
            <PmsReadOnly value={detail.projectLabel} />
          </PmsField>
        </div>
      </PmsBlock>
      {detail.sections.map((section) => (
        <PmsBlock key={section.key} title={pmsSectionTitle(section.key)}>
          <p className="leading-relaxed break-words whitespace-pre-wrap text-foreground select-text">
            {section.text}
          </p>
        </PmsBlock>
      ))}
    </div>
  );
}
