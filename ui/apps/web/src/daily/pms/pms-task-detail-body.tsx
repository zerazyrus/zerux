import { Spinner } from "~/components/ui/spinner";
import { useState } from "react";
import { pms } from "./pms-api";
import { toast } from "../toast";
import { pmsText } from "./pms-text";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import type { PmsDetailSectionKey, PmsItemDetail, PmsStatusOption } from "./pms-types";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsErrorText } from "./pms-store";

function sectionTitle(key: PmsDetailSectionKey): string {
  switch (key) {
    case "description":
      return pmsText("Description");
    case "steps":
      return pmsText("Steps to reproduce");
    case "expected":
      return pmsText("Expected result");
    case "actual":
      return pmsText("Actual result");
    case "solution":
      return pmsText("Solution");
  }
}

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
    <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto px-5 py-5 text-sm">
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
      <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2">
        {detail.category ? (
          <>
            <dt className="text-muted-foreground">{pmsText("Type")}</dt>
            <dd className="text-foreground">{detail.category}</dd>
          </>
        ) : null}
        <dt className="text-muted-foreground">{pmsText("Priority")}</dt>
        <dd className="text-foreground">{detail.priority || "—"}</dd>
      </dl>
      {detail.sections.map((section) => (
        <section key={section.key} className="flex flex-col gap-1.5">
          <h3 className="font-medium text-foreground">{sectionTitle(section.key)}</h3>
          <p className="leading-relaxed break-words whitespace-pre-wrap text-foreground select-text">
            {section.text}
          </p>
        </section>
      ))}
    </div>
  );
}
