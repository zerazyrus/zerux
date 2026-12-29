import { useCallback, useMemo, useState } from "react";
import {
  Menu,
  MenuCheckboxItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "~/components/ui/menu";
import { SelectButton } from "~/components/ui/select";
import { ToggleGroup, Toggle } from "~/components/ui/toggle-group";
import { pmsText } from "./pms-text";
import { PmsMultiPicker } from "./pms-multi-picker";
import { PmsQueueView } from "./pms-queue-view";
import { PmsDashboardOverviewView } from "./pms-dashboard-overview";
import { PmsDashboardReportView } from "./pms-dashboard-report";
import { pmsProjectLabel } from "./pms-queue-row-parts";
import { PMS_ALL_EMPLOYEES, storedChoice, usePmsStore } from "./pms-store";
import type { PmsItem } from "./pms-types";
import {
  PMS_QUEUE_ROLES,
  type PmsDashboardFilters,
  type PmsDashboardScope,
  type PmsQueueRole,
} from "./pms-dashboard-types";

const SECTION_KEY = "zerux:pms:dashboardSection";
const ROLES_KEY = "zerux:pms:queueRoles";
const SECTIONS = ["overview", "detail", "report"] as const;
type Section = (typeof SECTIONS)[number];

function roleLabel(role: PmsQueueRole | "all", mine: boolean): string {
  switch (role) {
    case "processing":
      return mine ? pmsText("I handle") : pmsText("Handles");
    case "verification":
      return mine ? pmsText("I verify") : pmsText("Verifies");
    case "analysis":
      return mine ? pmsText("I analyze") : pmsText("Analyzes");
    case "reception":
      return mine ? pmsText("I receive") : pmsText("Receives");
    default:
      return mine ? pmsText("All my roles") : pmsText("All roles");
  }
}

function storedRoles(): PmsQueueRole[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(ROLES_KEY) ?? '["processing"]');
    return PMS_QUEUE_ROLES.filter((role) => Array.isArray(saved) && saved.includes(role));
  } catch {
    return ["processing"];
  }
}

/** Keeps the previous array when PMS kept the same values, so the filters do not change and refetch. */
function sameOr(previous: string[], next: string[]): string[] {
  return previous.length === next.length && previous.every((value, i) => value === next[i])
    ? previous
    : next;
}

/** "Việc của tôi": the PMS Ticket Dashboard — overview, ranked queue and report under one set of filters. */
export function PmsDashboardView({
  onOpen,
  reloadKey,
}: {
  onOpen: (item: PmsItem) => void;
  reloadKey: number;
}) {
  const viewAs = usePmsStore((s) => s.viewAs);
  const setViewAs = usePmsStore((s) => s.setViewAs);
  const [section, setSection] = useState<Section>(() =>
    storedChoice(SECTION_KEY, SECTIONS, "detail"),
  );
  const [roles, setRoles] = useState<PmsQueueRole[]>(storedRoles);
  const [companies, setCompanies] = useState<string[]>([]);
  const [projectTypes, setProjectTypes] = useState<string[]>([]);
  const [projects, setProjects] = useState<string[]>([]);
  const [departments, setDepartments] = useState<string[]>([]);
  const [scope, setScope] = useState<PmsDashboardScope | null>(null);

  const filters = useMemo<PmsDashboardFilters>(
    () => ({
      roles,
      companies,
      projectTypes,
      projects,
      departments,
      ...(viewAs === "" ? {} : { user: viewAs === PMS_ALL_EMPLOYEES ? "" : viewAs }),
    }),
    [roles, companies, projectTypes, projects, departments, viewAs],
  );

  const onScope = useCallback((next: PmsDashboardScope) => {
    setScope(next);
    // PMS drops picked values without tickets left; follow it so the pickers show what applies.
    setCompanies((prev) => sameOr(prev, next.kept.companies));
    setProjectTypes((prev) => sameOr(prev, next.kept.projectTypes));
    setProjects((prev) => sameOr(prev, next.kept.projects));
    setDepartments((prev) => sameOr(prev, next.kept.departments));
  }, []);

  const showSection = (next: Section): void => {
    localStorage.setItem(SECTION_KEY, next);
    setSection(next);
  };

  const pickRoles = (next: PmsQueueRole[]): void => {
    localStorage.setItem(ROLES_KEY, JSON.stringify(next));
    setRoles(next);
  };

  const sectionProps = { filters, onScope, onOpen, reloadKey };
  const mine = viewAs === "";

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-5 py-2.5 sm:px-6">
        <ToggleGroup
          value={[section]}
          onValueChange={([value]) => {
            const next = SECTIONS.find((entry) => entry === value);
            if (next) {
              showSection(next);
            }
          }}
          aria-label={pmsText("Dashboard view")}
        >
          <Toggle value="overview">{pmsText("Overview")}</Toggle>
          <Toggle value="detail">{pmsText("Detail")}</Toggle>
          <Toggle value="report">{pmsText("Report")}</Toggle>
        </ToggleGroup>
        <PmsMultiPicker
          values={companies}
          onChange={setCompanies}
          options={(scope?.companies ?? []).map((name) => ({ value: name, label: name }))}
          allLabel={pmsText("All companies")}
          ariaLabel={pmsText("Company")}
          className="w-40"
        />
        <PmsMultiPicker
          values={projects}
          onChange={setProjects}
          options={(scope?.projects ?? []).map((name) => ({
            value: name,
            label: pmsProjectLabel(name),
          }))}
          allLabel={pmsText("All projects")}
          ariaLabel={pmsText("Project")}
          className="w-44"
        />
        {scope && scope.departments.length > 0 ? (
          <PmsMultiPicker
            values={departments}
            onChange={setDepartments}
            options={scope.departments.map((name) => ({ value: name, label: name }))}
            allLabel={pmsText("All departments")}
            ariaLabel={pmsText("Department")}
            className="w-40"
          />
        ) : null}
        {scope && scope.projectTypes.length > 1 ? (
          <ToggleGroup
            multiple
            value={projectTypes.length === 0 ? ["all"] : projectTypes}
            onValueChange={(next) =>
              setProjectTypes(
                next.includes("all") && projectTypes.length > 0
                  ? []
                  : next.filter((value) => value !== "all"),
              )
            }
            aria-label={pmsText("Project type")}
          >
            <Toggle value="all">{pmsText("All")}</Toggle>
            {scope.projectTypes.map((type) => (
              <Toggle key={type.value} value={type.value}>
                {type.label}
              </Toggle>
            ))}
          </ToggleGroup>
        ) : null}
        <Menu>
          <MenuTrigger render={<SelectButton size="sm" />} className="w-40">
            {roles.length === 0
              ? roleLabel("all", mine)
              : roles.length === 1
                ? roleLabel(roles[0] ?? "all", mine)
                : pmsText("{{count}} roles", { count: roles.length })}
          </MenuTrigger>
          <MenuPopup align="start">
            <MenuCheckboxItem
              checked={roles.length === 0}
              closeOnClick={false}
              onCheckedChange={() => pickRoles([])}
            >
              {roleLabel("all", mine)}
            </MenuCheckboxItem>
            <MenuSeparator />
            {PMS_QUEUE_ROLES.map((role) => (
              <MenuCheckboxItem
                key={role}
                checked={roles.includes(role)}
                closeOnClick={false}
                onCheckedChange={(checked) =>
                  pickRoles(
                    PMS_QUEUE_ROLES.filter((entry) =>
                      entry === role ? checked : roles.includes(entry),
                    ),
                  )
                }
              >
                {roleLabel(role, mine)}
              </MenuCheckboxItem>
            ))}
          </MenuPopup>
        </Menu>
      </div>
      {section === "overview" ? (
        <PmsDashboardOverviewView
          {...sectionProps}
          onPickProject={(name) => {
            setProjects([name]);
            showSection("detail");
          }}
          onPickUser={(id) => {
            setViewAs(id);
            showSection("detail");
          }}
        />
      ) : section === "report" ? (
        <PmsDashboardReportView {...sectionProps} />
      ) : (
        <PmsQueueView {...sectionProps} />
      )}
    </div>
  );
}
