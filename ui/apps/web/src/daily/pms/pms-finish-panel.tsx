import { useState } from "react";
import { pms } from "./pms-api";
import { toast } from "../toast";
import { pmsText } from "./pms-text";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Textarea } from "~/components/ui/textarea";
import { Spinner } from "~/components/ui/spinner";

import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import type { PmsFormField, PmsItemDetail } from "./pms-types";
import { PmsFieldForm, pmsFieldsFilled } from "./pms-field-form";
import { pmsErrorText } from "./pms-store";

/** Where a ticket goes when its processing is done (Kiểm thử / Kết thúc phases of the PMS workflow). */
const FINISH_STATUSES = [
  "Testing",
  "Pending Golive",
  "Wait Close",
  "Closed",
  "Wait For Response",
  "Cancel",
  "Reject",
];

/** `/pms ticket finish`: cause + solution + commit on the ticket, the next status, linked task closed. */
export function PmsFinishPanel({
  detail,
  onFinished,
  onClose,
}: {
  detail: PmsItemDetail;
  onFinished: (next: PmsItemDetail) => void;
  onClose: () => void;
}) {
  const choices = detail.nextStatuses.filter((option) => FINISH_STATUSES.includes(option.value));
  const [status, setStatus] = useState(
    () => choices.find((option) => option.value === "Testing")?.value ?? choices[0]?.value ?? "",
  );
  const [cause, setCause] = useState("");
  const [solution, setSolution] = useState("");
  const [gitCommit, setGitCommit] = useState("");
  const [fields, setFields] = useState<PmsFormField[]>([]);
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const ready = !busy && status !== "" && pmsFieldsFilled(fields, values);

  const submit = async (): Promise<void> => {
    setBusy(true);
    setError(null);
    const attempt = async () => {
      try {
        const result = await pms.finishTicket({
          ticketId: detail.id,
          status,
          cause,
          solution,
          gitCommit,
          fields: values,
        });
        if (result.needs === "fields") {
          setFields(result.fields);
          return;
        }
        onFinished(result.detail);
        toast.success(
          pmsText("{{item}} moved to {{status}}", {
            item: detail.number,
            status,
          }),
        );
        onClose();
      } catch (err) {
        setError(pmsErrorText(err));
      }
    };
    await attempt();
    setBusy(false);
  };

  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {choices.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {pmsText("PMS allows no finishing move from this status.")}
        </p>
      ) : (
        <PmsPicker
          value={status}
          onChange={setStatus}
          options={pmsStatusPicks(
            choices.map((option) => option.value),
            choices,
          )}
          className="w-full"
        />
      )}
      <Textarea
        value={cause}
        onChange={(event) => setCause(event.target.value)}
        placeholder={pmsText("Root cause, in the user’s words")}
        size="sm"
      />
      <Textarea
        value={solution}
        onChange={(event) => setSolution(event.target.value)}
        placeholder={pmsText("Solution, in the user’s words")}
        size="sm"
      />
      <Input
        value={gitCommit}
        onChange={(event) => setGitCommit(event.target.value)}
        placeholder={pmsText("Git commit / MR link")}
        size="sm"
        font="mono"
      />
      {fields.length > 0 ? (
        <PmsFieldForm fields={fields} values={values} onChange={setValues} ticketUrl={detail.url} />
      ) : null}
      {error ? <p className="text-xs break-words text-destructive-foreground">{error}</p> : null}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" size="sm" onClick={onClose}>
          {pmsText("Cancel")}
        </Button>
        <Button type="submit" size="sm" disabled={!ready}>
          {busy ? <Spinner /> : null}
          {pmsText("Finish")}
        </Button>
      </div>
    </form>
  );
}
