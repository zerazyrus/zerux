import { pmsText } from "./pms-text";
import { Input } from "~/components/ui/input";
import { Textarea } from "~/components/ui/textarea";

import { PmsPicker } from "./pms-picker";
import { PmsReferencePicker, PmsUserPicker } from "./pms-record-picker";
import type { PmsFormField, PmsReferenceField } from "./pms-types";

/** Fields the PMS "Cập nhật tình trạng" modal would require before this move. */
export function PmsFieldForm({
  fields,
  values,
  onChange,
}: {
  fields: PmsFormField[];
  values: Record<string, string>;
  onChange: (values: Record<string, string>) => void;
}) {
  const set = (field: string, value: string): void => onChange({ ...values, [field]: value });
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">
        {pmsText("PMS requires these fields for this step:")}
      </p>
      {fields.map((field) => (
        <label key={field.field} className="flex flex-col gap-1.5">
          <span className="text-xs font-medium text-foreground">{field.label}</span>
          {field.kind === "textarea" ? (
            <Textarea
              value={values[field.field] ?? ""}
              onChange={(event) => set(field.field, event.target.value)}
              size="sm"
            />
          ) : field.kind === "date" ? (
            <Input
              type="date"
              value={values[field.field] ?? ""}
              onChange={(event) => set(field.field, event.target.value)}
              size="sm"
            />
          ) : field.kind === "picklist" ? (
            <PmsPicker
              value={values[field.field] ?? ""}
              onChange={(value) => set(field.field, value)}
              options={field.options ?? []}
              className="w-full"
            />
          ) : field.kind === "user" ? (
            <PmsUserPicker
              label={field.label}
              value={values[field.field] ?? ""}
              onChange={(id) => set(field.field, id)}
            />
          ) : field.kind === "reference" ? (
            <PmsReferencePicker
              field={field.field as PmsReferenceField}
              label={field.label}
              value={values[field.field] ?? ""}
              onChange={(id) => set(field.field, id)}
            />
          ) : (
            <Input
              value={values[field.field] ?? ""}
              onChange={(event) => set(field.field, event.target.value)}
              size="sm"
            />
          )}
        </label>
      ))}
    </div>
  );
}

export function pmsFieldsFilled(fields: PmsFormField[], values: Record<string, string>): boolean {
  return fields.every((field) => (values[field.field] ?? "").trim());
}
