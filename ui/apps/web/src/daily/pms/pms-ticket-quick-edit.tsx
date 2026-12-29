import { useState } from "react";
import { Expand } from "lucide-react";
import { pmsText } from "./pms-text";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Textarea } from "~/components/ui/textarea";
import { ToggleGroup, Toggle } from "~/components/ui/toggle-group";
import { PmsBlock, PmsField, PmsReadOnly, pmsSectionTitle } from "./pms-block";
import { PmsPicker } from "./pms-picker";
import { PmsReferencePicker, PmsUserPicker } from "./pms-record-picker";

import type {
  PmsDetailSectionKey,
  PmsItemDetail,
  PmsReferenceField,
  PmsStatusOption,
  PmsTicketEditField,
  PmsTicketExtras,
} from "./pms-types";
import { PmsImageViewer } from "./pms-image-viewer";

export type PmsTicketDraft = Record<PmsTicketEditField, string>;

/** When each ticket category applies, as the PMS status modal explains it under the chips. */
function categoryHint(category: string): string | null {
  switch (category) {
    case "Bug":
      return pmsText(
        "A feature behaves wrongly. Project: a bug in the customer’s customization. R&D: a core bug that affects every site.",
      );
    case "Change Request":
      return pmsText(
        "The customer asks for a new feature or a business change outside the agreed scope. Project only.",
      );
    case "Improve":
      return pmsText(
        "A feature works but should work better. Project: an improvement for the customer. R&D: a product improvement that goes into core.",
      );
    case "Feedback":
      return pmsText(
        "An opinion or idea that is not a concrete request yet. Once agreed, move it to Improvement or Change request.",
      );
    case "Setup":
      return pmsText(
        "Site rollout, license upgrade or environment setup for a customer. Project only.",
      );
    case "support":
      return pmsText(
        "Guidance, training, renewal or data fixes for a customer, with no code change. Project only.",
      );
    case "portal_mini_app":
      return pmsText("Requests about the customer’s Portal / Mini app, e.g. a Portal account.");
    case "Other":
      return pmsText("Internal work, or anything the other categories do not cover.");
    default:
      return null;
  }
}

function Dot({ color }: { color: string | null }) {
  return color && color !== "#ffffff" ? (
    <span className="size-2 shrink-0 rounded-full" style={{ backgroundColor: color }} />
  ) : null;
}

function PicklistSelect({
  value,
  options,
  disabled,
  onChange,
  label,
}: {
  value: string;
  options: PmsStatusOption[] | undefined;
  disabled: boolean;
  onChange: (value: string) => void;
  label: string;
}) {
  return (
    <PmsPicker
      value={value}
      onChange={onChange}
      disabled={disabled}
      ariaLabel={label}
      className="w-full"
      options={(options ?? []).map((option) => ({
        value: option.value,
        label: option.label,
        node: (
          <span className="flex min-w-0 items-center gap-2">
            <Dot color={option.color} />
            <span className="truncate">{option.label}</span>
          </span>
        ),
      }))}
    />
  );
}

function Segmented({
  value,
  options,
  disabled,
  onChange,
  label,
}: {
  value: string;
  options: PmsStatusOption[] | undefined;
  disabled: boolean;
  onChange: (value: string) => void;
  label: string;
}) {
  return (
    <ToggleGroup
      value={[value]}
      disabled={disabled}
      aria-label={label}
      className="w-full"
      onValueChange={([next]) => next && onChange(next)}
    >
      {(options ?? []).map((option) => (
        <Toggle key={option.value} value={option.value} className="flex-1">
          {option.label}
        </Toggle>
      ))}
    </ToggleGroup>
  );
}

/** Formatted text stays as it is until the user agrees to replace it with plain text. */
function TextField({
  label,
  value,
  formatted,
  disabled,
  onChange,
}: {
  label: string;
  value: string;
  formatted: boolean;
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  const [asPlain, setAsPlain] = useState(false);
  if (formatted && !asPlain) {
    return (
      <PmsField as="div" label={label}>
        <PmsReadOnly value={value} />
        <p className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
          {pmsText("Has formatting in PMS. Saving an edit here keeps only the text.")}
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={disabled}
            onClick={() => setAsPlain(true)}
          >
            {pmsText("Edit as plain text")}
          </Button>
        </p>
      </PmsField>
    );
  }
  return (
    <PmsField label={label}>
      {/* The dialog scrolls, so the text shows in full instead of scrolling inside its own box. */}
      <Textarea
        value={value}
        rows={3}
        size="sm"
        disabled={disabled}
        className="*:max-h-none"
        onChange={(event) => onChange(event.target.value)}
      />
    </PmsField>
  );
}

/** The PMS ticket status modal's blocks: category, ticket info, customer, problem, assignment. */
export function PmsTicketQuickEdit({
  detail,
  ticket,
  draft,
  disabled,
  onChange,
}: {
  detail: PmsItemDetail;
  ticket: PmsTicketExtras;
  draft: PmsTicketDraft;
  disabled: boolean;
  onChange: (field: PmsTicketEditField, value: string) => void;
}) {
  const category = draft.ticketcategories;
  const hint = categoryHint(category);
  const [imageIndex, setImageIndex] = useState<number | null>(null);
  const picklist = (field: PmsTicketEditField, label: string) => (
    <PmsField label={label}>
      <PicklistSelect
        label={label}
        value={draft[field]}
        options={ticket.options[field]}
        disabled={disabled}
        onChange={(value) => onChange(field, value)}
      />
    </PmsField>
  );
  const reference = (field: PmsReferenceField, label: string, name: string | null) => (
    <PmsField label={label}>
      <PmsReferencePicker
        field={field}
        label={label}
        value={draft[field]}
        saved={{ id: ticket.values[field], name }}
        disabled={disabled}
        onChange={(id) => onChange(field, id)}
      />
    </PmsField>
  );
  const user = (field: PmsTicketEditField, label: string, name: string | null) => (
    <PmsField label={label}>
      <PmsUserPicker
        label={label}
        value={draft[field]}
        saved={{ id: ticket.values[field], name }}
        disabled={disabled}
        onChange={(id) => onChange(field, id)}
      />
    </PmsField>
  );
  const text = (key: PmsDetailSectionKey, field: PmsTicketEditField) => (
    <TextField
      label={pmsSectionTitle(key)}
      value={draft[field]}
      formatted={ticket.formatted.includes(field)}
      disabled={disabled}
      onChange={(value) => onChange(field, value)}
    />
  );
  // PMS asks for these of bugs only, but a ticket moved to another category keeps them.
  const showsBugText = (field: PmsTicketEditField): boolean =>
    category === "Bug" || ticket.values[field] !== "";
  return (
    <div className="flex flex-col gap-4">
      <PmsBlock title={pmsText("Type")}>
        <div className="flex flex-wrap gap-1.5">
          {(ticket.options.ticketcategories ?? []).map((option) => (
            <Button
              key={option.value}
              variant="outline"
              className={
                option.value === category ? "border-primary bg-primary/8" : "text-muted-foreground"
              }
              size="sm"
              disabled={disabled}
              aria-pressed={option.value === category}
              onClick={() => onChange("ticketcategories", option.value)}
            >
              <Dot color={option.color} />
              {option.label}
            </Button>
          ))}
        </div>
        {hint ? (
          <p className="mt-3 rounded-lg bg-muted/60 px-3 py-2 text-xs leading-relaxed text-muted-foreground">
            {hint}
          </p>
        ) : null}
      </PmsBlock>

      <PmsBlock title={pmsText("Ticket")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          <PmsField label={pmsText("Title")} className="@2xl:col-span-2">
            <Input
              value={draft.ticket_title}
              disabled={disabled}
              onChange={(event) => onChange("ticket_title", event.target.value)}
              size="sm"
            />
          </PmsField>
          <PmsField label={pmsText("Track")}>
            <Segmented
              label={pmsText("Track")}
              value={draft.helpdesk_project_type}
              options={ticket.options.helpdesk_project_type}
              disabled={disabled}
              onChange={(value) => onChange("helpdesk_project_type", value)}
            />
          </PmsField>
          {picklist("helpdesk_subcategory", pmsText("Area"))}
          {picklist("ticketpriorities", pmsText("Priority"))}
          <PmsField label={pmsText("Importance")}>
            <Segmented
              label={pmsText("Importance")}
              value={draft.importance_level}
              options={ticket.options.importance_level}
              disabled={disabled}
              onChange={(value) => onChange("importance_level", value)}
            />
          </PmsField>
          {category === "Bug" ? picklist("ticketseverities", pmsText("Severity")) : null}
          {category === "Bug" ? picklist("helpdesk_bug_type", pmsText("Bug type")) : null}
          <PmsField label={pmsText("Wanted by")}>
            <Input
              type="date"
              value={draft.expected_date}
              disabled={disabled}
              onChange={(event) => onChange("expected_date", event.target.value)}
              size="sm"
            />
          </PmsField>
        </div>
      </PmsBlock>

      <PmsBlock title={pmsText("Customer")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          {picklist("helpdesk_customer_group", pmsText("Customer group"))}
          {reference("related_cpinstance", pmsText("Install link"), ticket.install)}
          {reference("related_project", pmsText("Project"), detail.projectLabel)}
          {reference("parent_id", pmsText("Organization"), ticket.account)}
          {reference("contact_id", pmsText("Contact"), ticket.contact)}
          {picklist("helpdesk_source", pmsText("Source"))}
        </div>
      </PmsBlock>

      <PmsBlock title={pmsText("Problem details")}>
        <div className="flex flex-col gap-4">
          {text("description", "description")}
          {showsBugText("steps_to_reproduce") ? text("steps", "steps_to_reproduce") : null}
          {showsBugText("expected_result") ? text("expected", "expected_result") : null}
          {showsBugText("actual_result") ? text("actual", "actual_result") : null}
          {text("solution", "solution")}
          {ticket.images.length > 0 ? (
            <PmsField as="div" label={pmsText("Images")}>
              <div className="flex flex-wrap gap-2">
                {ticket.images.map((image, index) => (
                  <button
                    key={image.url}
                    type="button"
                    title={image.name}
                    onClick={() => setImageIndex(index)}
                    className="group relative size-20 cursor-pointer overflow-hidden rounded-lg border outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <img src={image.url} alt={image.name} className="size-full object-cover" />
                    <Expand className="absolute top-1 right-1 size-3.5 text-white opacity-0 drop-shadow group-hover:opacity-100" />
                  </button>
                ))}
              </div>
              <PmsImageViewer
                images={ticket.images}
                index={imageIndex}
                onIndexChange={setImageIndex}
              />
            </PmsField>
          ) : null}
        </div>
      </PmsBlock>

      <PmsBlock title={pmsText("Assignment")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          {user("reception_user_id", pmsText("Received by"), ticket.reception)}
          {user("verification_user_id", pmsText("Verified by"), ticket.verification)}
          {user("processing_user_id", pmsText("Handled by"), ticket.processing)}
          <PmsField as="div" label={pmsText("Followers")} className="@2xl:col-span-3">
            <PmsReadOnly value={ticket.followers.join(", ")} />
          </PmsField>
        </div>
      </PmsBlock>
    </div>
  );
}
