import { useState, type ReactNode } from "react";
import { Expand } from "lucide-react";
import { pmsText } from "./pms-text";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { ToggleGroup, Toggle } from "~/components/ui/toggle-group";
import { PmsPicker } from "./pms-picker";

import { cn } from "~/lib/utils";
import type {
  PmsDetailSectionKey,
  PmsItemDetail,
  PmsStatusOption,
  PmsTicketEditField,
  PmsTicketExtras,
} from "./pms-types";
import { PmsImageViewer } from "./pms-image-viewer";

export type PmsTicketDraft = Record<PmsTicketEditField, string>;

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

function Block({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-3">
      <h3 className="text-sm font-medium text-foreground">{title}</h3>
      {children}
    </section>
  );
}

function Field({
  label,
  className,
  children,
}: {
  label: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <label className={cn("flex min-w-0 flex-col gap-1.5", className)}>
      <span className="text-xs text-muted-foreground">{label}</span>
      {children}
    </label>
  );
}

function ReadOnly({ value }: { value: string | null }) {
  return (
    <span className="min-h-7 truncate py-1 text-sm text-foreground select-text">
      {value || <span className="text-muted-foreground">—</span>}
    </span>
  );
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
    <Field label={label}>
      <PicklistSelect
        label={label}
        value={draft[field]}
        options={ticket.options[field]}
        disabled={disabled}
        onChange={(value) => onChange(field, value)}
      />
    </Field>
  );
  return (
    <div className="flex flex-col gap-7">
      <Block title={pmsText("Type")}>
        <div className="flex flex-wrap gap-1.5">
          {(ticket.options.ticketcategories ?? []).map((option) => (
            <Button
              key={option.value}
              variant={option.value === category ? "outline" : "ghost-muted"}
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
        {hint ? <p className="text-xs text-muted-foreground">{hint}</p> : null}
      </Block>

      <Block title={pmsText("Ticket")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          <Field label={pmsText("Title")} className="@2xl:col-span-2">
            <Input
              value={draft.ticket_title}
              disabled={disabled}
              onChange={(event) => onChange("ticket_title", event.target.value)}
              size="sm"
            />
          </Field>
          <Field label={pmsText("Track")}>
            <Segmented
              label={pmsText("Track")}
              value={draft.helpdesk_project_type}
              options={ticket.options.helpdesk_project_type}
              disabled={disabled}
              onChange={(value) => onChange("helpdesk_project_type", value)}
            />
          </Field>
          {picklist("helpdesk_subcategory", pmsText("Area"))}
          {picklist("ticketpriorities", pmsText("Priority"))}
          <Field label={pmsText("Importance")}>
            <Segmented
              label={pmsText("Importance")}
              value={draft.importance_level}
              options={ticket.options.importance_level}
              disabled={disabled}
              onChange={(value) => onChange("importance_level", value)}
            />
          </Field>
          {category === "Bug" ? picklist("ticketseverities", pmsText("Severity")) : null}
          {category === "Bug" ? picklist("helpdesk_bug_type", pmsText("Bug type")) : null}
          <Field label={pmsText("Wanted by")}>
            <Input
              type="date"
              value={draft.expected_date}
              disabled={disabled}
              onChange={(event) => onChange("expected_date", event.target.value)}
              size="sm"
            />
          </Field>
        </div>
      </Block>

      <Block title={pmsText("Customer")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          {picklist("helpdesk_customer_group", pmsText("Customer group"))}
          <Field label={pmsText("Install link")}>
            <ReadOnly value={ticket.install} />
          </Field>
          <Field label={pmsText("Project")}>
            <ReadOnly value={detail.projectLabel} />
          </Field>
          <Field label={pmsText("Organization")}>
            <ReadOnly value={ticket.account} />
          </Field>
          <Field label={pmsText("Contact")}>
            <ReadOnly value={ticket.contact} />
          </Field>
          <Field label={pmsText("Source")}>
            <ReadOnly value={ticket.source} />
          </Field>
        </div>
      </Block>

      <Block title={pmsText("Problem details")}>
        <div className="flex flex-col gap-4">
          {detail.sections.map((section) => (
            <section key={section.key} className="flex flex-col gap-1.5">
              <h4 className="text-xs text-muted-foreground">{sectionTitle(section.key)}</h4>
              <p className="text-sm leading-relaxed break-words whitespace-pre-wrap text-foreground select-text">
                {section.text}
              </p>
            </section>
          ))}
          {ticket.images.length > 0 ? (
            <section className="flex flex-col gap-1.5">
              <h4 className="text-xs text-muted-foreground">{pmsText("Images")}</h4>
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
            </section>
          ) : null}
        </div>
      </Block>

      <Block title={pmsText("Assignment")}>
        <div className="grid grid-cols-1 gap-x-4 gap-y-3 @2xl:grid-cols-3">
          <Field label={pmsText("Received by")}>
            <ReadOnly value={ticket.reception} />
          </Field>
          <Field label={pmsText("Verified by")}>
            <ReadOnly value={ticket.verification} />
          </Field>
          <Field label={pmsText("Handled by")}>
            <ReadOnly value={ticket.processing} />
          </Field>
          <Field label={pmsText("Followers")} className="@2xl:col-span-3">
            <ReadOnly value={ticket.followers.join(", ")} />
          </Field>
        </div>
      </Block>
    </div>
  );
}
