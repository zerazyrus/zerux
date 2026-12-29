import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Spinner } from "~/components/ui/spinner";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { pmsProjectLabel } from "./pms-queue-row-parts";
import { Pager } from "./pms-queue-sections";
import {
  bucketLabel,
  Change,
  DrillDialog,
  groupLabel,
  LegendKey,
  Metric,
  ReportError,
  ReportHeading,
  ReportHint,
  ReportSection,
  ReportTabs,
  typeLabel,
  type DrillQuery,
} from "./pms-dashboard-report-parts";
import { REPORT_COLUMNS, ReportTable, type ReportColumn } from "./pms-dashboard-volume-table";
import {
  BugList,
  CHART_MODES,
  FlowChart,
  prioritySeries,
  StackChart,
  StandingNote,
  typeSeries,
  type ChartMode,
} from "./pms-dashboard-volume-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { pmsErrorText, storedChoice } from "./pms-store";
import {
  PMS_DASHBOARD_REPORT_GROUPS,
  PMS_NO_PROJECT,
  PMS_TICKET_TYPES,
  type PmsBugGroup,
  type PmsDashboardReport,
  type PmsDashboardReportGroup,
  type PmsDashboardReportRow,
} from "./pms-dashboard-types";

const GROUP_KEY = "zerux:pms:reportGroup";
const SORT_KEY = "zerux:pms:reportSort";
const CHART_KEY = "zerux:pms:reportChart";
// Report.js PAGE_SIZE.
const TABLE_PAGE_SIZE = 10;

/** "Tiếp nhận & hoàn thành": tickets created and completed per period, bug origins, and the table per project/category/type. */
export function PmsDashboardVolumeReport({
  filters,
  period,
  picked,
  reloadKey,
  onOpen,
  onLoaded,
  onPick,
}: PmsDashboardReportViewProps) {
  const [group, setGroup] = useState<PmsDashboardReportGroup>(() =>
    storedChoice(GROUP_KEY, PMS_DASHBOARD_REPORT_GROUPS, "project"),
  );
  const [sort, setSort] = useState<ReportColumn>(() =>
    storedChoice(SORT_KEY, REPORT_COLUMNS, "completed"),
  );
  const [chart, setChart] = useState<ChartMode>(() => storedChoice(CHART_KEY, CHART_MODES, "flow"));
  const [page, setPage] = useState(1);
  const [data, setData] = useState<PmsDashboardReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drill, setDrill] = useState<DrillQuery | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .dashboardReport({ filters, period, picked })
      .then((next) => {
        if (request === latestRequest.current) {
          setData(next);
          setPage(1);
          onLoaded(next.scope, next.frame);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [filters, period, picked, reloadKey, onLoaded]);

  const shown = data?.frame.period === period ? data : null;
  const rowLabel = (row: PmsDashboardReportRow): string =>
    group === "project"
      ? pmsProjectLabel(row.key)
      : group === "type"
        ? typeLabel(PMS_TICKET_TYPES.find((type) => type === row.key) ?? "other")
        : row.label || pmsText("No category");

  const value = (row: PmsDashboardReportRow): number =>
    sort === "rate"
      ? row.created
        ? row.done / row.created
        : 0
      : sort === "change"
        ? row.completed - row.previousCompleted
        : row[sort];
  const unset = (row: PmsDashboardReportRow): number =>
    row.key === "" || row.key === PMS_NO_PROJECT ? 1 : 0;
  // Report.js renderTable: rows with any count, unset project/category last whatever the sort.
  const rows = (shown?.groups[group] ?? [])
    .filter((row) => row.created || row.completed || row.previousCompleted)
    .sort(
      (a, b) =>
        unset(a) - unset(b) ||
        value(b) - value(a) ||
        b.completed - a.completed ||
        rowLabel(a).localeCompare(rowLabel(b)),
    );
  const flowMax = Math.max(1, ...rows.flatMap((row) => [row.created, row.completed]));

  if (!shown) {
    return (
      <>
        {error ? (
          <div className="px-5 pt-4 sm:px-6">
            <ReportError text={error} />
          </div>
        ) : null}
        {loading ? (
          <div className="flex justify-center py-8">
            <Spinner size="md" tone="muted" />
          </div>
        ) : null}
      </>
    );
  }

  const { frame } = shown;
  const pickedLabel = bucketLabel(frame.picked);
  const open = (
    source: DrillQuery["source"],
    state: DrillQuery["state"],
    title: string,
    row?: PmsDashboardReportRow,
  ): void =>
    setDrill({
      source,
      state,
      bucket: frame.picked,
      until: "",
      group: row ? group : "",
      key: row?.key ?? "",
      title: row ? `${title} · ${rowLabel(row)} · ${pickedLabel}` : `${title} · ${pickedLabel}`,
    });
  const openBug = (bugGroup: PmsBugGroup, head: string, value: string, label: string): void =>
    setDrill({
      source: "created",
      state: "",
      bucket: frame.picked,
      until: "",
      group: bugGroup,
      key: value,
      title: `${head}: ${label} · ${pickedLabel}`,
    });
  // A running period compares with the same span of the previous one, a past one with all of it.
  const previousNote = (count: number): string =>
    frame.cutoff
      ? pmsText("Same span before: {{count}}", { count })
      : pmsText("Previous: {{count}}", { count });

  const createdTitle = pmsText("Created");
  const completedTitle = pmsText("Completed");
  const openTitle = pmsText("New, still open");
  const overdueTitle = pmsText("Overdue");
  const doneTitle = pmsText("Done");
  const originTitle = pmsText("Origin");
  const causeTitle = pmsText("Cause");
  const series = chart === "priority" ? prioritySeries(shown.priorities) : typeSeries();

  return (
    <div
      className={cn(
        "flex flex-col gap-6 px-5 pt-5 pb-6 transition-opacity sm:px-6",
        loading && "opacity-60",
      )}
    >
      {error ? <ReportError text={error} /> : null}
      <div className="grid grid-cols-2 gap-x-6 gap-y-3 lg:grid-cols-4">
        <Metric
          title={createdTitle}
          value={shown.created}
          note={previousNote(shown.previousCreated)}
          onClick={() => open("created", "", createdTitle)}
        >
          <Change now={shown.created} before={shown.previousCreated} />
        </Metric>
        <Metric
          title={completedTitle}
          value={shown.completed}
          note={previousNote(shown.previousCompleted)}
          onClick={() => open("completed", "", completedTitle)}
        >
          <Change now={shown.completed} before={shown.previousCompleted} />
        </Metric>
        <Metric
          title={openTitle}
          value={shown.open}
          tone="text-warning-foreground"
          note={pmsText("{{percent}}% of new tickets", {
            percent: shown.created ? Math.round((shown.open / shown.created) * 100) : 0,
          })}
          onClick={() => open("created", "open", openTitle)}
        />
        <Metric
          title={overdueTitle}
          value={shown.overdue}
          tone="text-destructive-foreground"
          note={pmsText("New tickets still open past their due date")}
          onClick={() => open("created", "overdue", overdueTitle)}
        />
      </div>
      <ReportSection
        head={
          <>
            <ReportTabs
              value={chart}
              options={[
                { value: "flow", label: pmsText("Created / Completed") },
                { value: "type", label: pmsText("By type") },
                { value: "priority", label: pmsText("By priority") },
              ]}
              onChange={(next) => {
                localStorage.setItem(CHART_KEY, next);
                setChart(next);
              }}
              ariaLabel={pmsText("Chart")}
            />
            <div className="ml-auto flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground">
              {chart === "flow" ? (
                <>
                  <LegendKey label={createdTitle} className="bg-muted-foreground/40" />
                  <LegendKey label={completedTitle} className="bg-info" />
                </>
              ) : (
                series.map((part) => (
                  <LegendKey
                    key={part.key}
                    label={part.label}
                    className={part.className}
                    color={part.color}
                  />
                ))
              )}
            </div>
          </>
        }
      >
        {chart === "flow" ? (
          <FlowChart trend={shown.trend} picked={frame.picked} onPick={onPick} />
        ) : (
          <StackChart trend={shown.trend} series={series} picked={frame.picked} onPick={onPick} />
        )}
      </ReportSection>
      <ReportSection
        head={
          <>
            <ReportHeading>{pmsText("Bug origin")}</ReportHeading>
            <ReportHint
              text={pmsText(
                "Bug tickets created in the period, by the error origin and error cause recorded on the ticket. Not recorded means the field is empty.",
              )}
            />
            <span className="ml-auto text-xs text-muted-foreground">{pickedLabel}</span>
          </>
        }
      >
        <div className="grid gap-x-12 gap-y-6 lg:grid-cols-2">
          <BugList
            title={originTitle}
            rows={shown.bugs.error_origin}
            onOpen={(row) => openBug("error_origin", originTitle, row.value, row.label)}
          />
          <BugList
            title={causeTitle}
            rows={shown.bugs.error_cause}
            onOpen={(row) => openBug("error_cause", causeTitle, row.value, row.label)}
          />
        </div>
      </ReportSection>
      <ReportSection
        head={
          <>
            <ReportHeading>{pmsText("By")}</ReportHeading>
            <ReportTabs
              value={group}
              options={PMS_DASHBOARD_REPORT_GROUPS.map((entry) => ({
                value: entry,
                label: groupLabel(entry),
              }))}
              onChange={(next) => {
                localStorage.setItem(GROUP_KEY, next);
                setGroup(next);
                setPage(1);
              }}
            />
            <span className="ml-auto text-xs text-muted-foreground">{pickedLabel}</span>
          </>
        }
      >
        {shown.standing ? <StandingNote standing={shown.standing} /> : null}
        <ReportTable
          group={group}
          rows={rows.slice((page - 1) * TABLE_PAGE_SIZE, page * TABLE_PAGE_SIZE)}
          rowLabel={rowLabel}
          open={open}
          sort={sort}
          onSort={(column) => {
            localStorage.setItem(SORT_KEY, column);
            setSort(column);
            setPage(1);
          }}
          flowMax={flowMax}
          titles={{
            created: createdTitle,
            completed: completedTitle,
            open: openTitle,
            overdue: overdueTitle,
            done: doneTitle,
          }}
        />
        {rows.length > TABLE_PAGE_SIZE ? (
          <div className="flex justify-end">
            <Pager
              page={page}
              pageCount={Math.ceil(rows.length / TABLE_PAGE_SIZE)}
              onPage={setPage}
            />
          </div>
        ) : null}
      </ReportSection>
      <DrillDialog query={drill} filters={filters} onClose={() => setDrill(null)} onOpen={onOpen} />
    </div>
  );
}
