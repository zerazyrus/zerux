import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { useEffect, useEffectEvent, useState } from "react";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { SettingsGroup } from "~/components/settings/SettingsGroup";
import { toast } from "../toast";
import { callDaily, failureText } from "../call";
import { Button } from "~/components/ui/button";
import { Checkbox } from "~/components/ui/checkbox";
import { Label } from "~/components/ui/label";
import {
  Dialog,
  DialogPopup,
  DialogDescription,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "~/components/ui/dialog";
import { Spinner } from "~/components/ui/spinner";

import type {
  GitGraphAction,
  GitGraphBranch,
  GitGraphRepoInfo,
  GitGraphRepoSettings,
} from "./git-graph-types";
import { useGitGraphStore } from "./git-graph-store";
import { GitGraphRemotesSection } from "./git-graph-remotes-section";
import {
  GitGraphIssueLinkingSection,
  GitGraphUserSection,
} from "./git-graph-repo-settings-sections";

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <h3 className="text-sm font-medium text-foreground">{title}</h3>
      <SettingsGroup>{children}</SettingsGroup>
    </section>
  );
}

function OptionCheckbox({
  checked,
  label,
  onChange,
}: {
  checked: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  return (
    <Label className="flex px-4 py-3 font-normal">
      <Checkbox checked={checked} onCheckedChange={(value) => onChange(value === true)} />
      {label}
    </Label>
  );
}

export function GitGraphRepoSettingsDialog({
  open,
  onOpenChange,
  environmentId,
  repoId,
  cwd,
  settings,
  selectedRefs,
  branches,
  onRun,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  environmentId: EnvironmentId;
  repoId: string;
  cwd: string;
  settings: GitGraphRepoSettings;
  selectedRefs: string[] | null;
  branches: GitGraphBranch[];
  onRun: (action: GitGraphAction) => Promise<boolean>;
}) {
  const gt = useGT();
  const saveRepoSettings = useGitGraphStore((s) => s.saveRepoSettings);
  const [info, setInfo] = useState<GitGraphRepoInfo | null>(null);
  const [busy, setBusy] = useState(false);

  const loadInfo = async () => {
    try {
      setInfo(
        await callDaily<GitGraphRepoInfo>(environmentId, "gitGraph", "repoInfo", {
          worktreePath: cwd,
        }),
      );
    } catch (error) {
      toast.error(gt`Could not read repository settings`, {
        description: failureText(error),
      });
    }
  };

  const read = useEffectEvent(loadInfo);
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the user and the remotes from the server each time the dialog opens
  useEffect(() => {
    if (open) {
      void read();
    }
  }, [open]);

  const run = async (action: GitGraphAction): Promise<boolean> => {
    setBusy(true);
    const ok = await onRun(action);
    await loadInfo();
    setBusy(false);
    return ok;
  };

  const update = (patch: Partial<GitGraphRepoSettings>): void => {
    saveRepoSettings(environmentId, repoId, { ...settings, ...patch }).then(
      () => toast.success(gt`Repository settings saved`),
      (error: unknown) =>
        toast.error(gt`Could not save repository settings`, {
          description: failureText(error),
        }),
    );
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup className="max-w-2xl" data-testid="git-graph-settings">
        <DialogHeader>
          <DialogTitle>{gt`Repository Settings`}</DialogTitle>
          <DialogDescription className="flex items-center gap-2">
            {repoId.split(/[\\/]/).findLast(Boolean)}
            {busy ? <Spinner size="sm" /> : null}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel className="space-y-6">
          <Section title={gt`User Details`}>
            <GitGraphUserSection info={info} busy={busy} onRun={run} />
          </Section>
          <Section title={gt`Graph`}>
            <OptionCheckbox
              checked={settings.showStashes}
              label={gt`Show stashes`}
              onChange={(showStashes) => update({ showStashes })}
            />
            <OptionCheckbox
              checked={settings.showTags}
              label={gt`Show tags`}
              onChange={(showTags) => update({ showTags })}
            />
            <OptionCheckbox
              checked={settings.includeReflogs}
              label={gt`Include commits only mentioned by reflogs`}
              onChange={(includeReflogs) => update({ includeReflogs })}
            />
            <OptionCheckbox
              checked={settings.firstParentOnly}
              label={gt`Only follow the first parent of commits`}
              onChange={(firstParentOnly) => update({ firstParentOnly })}
            />
          </Section>
          <Section title={gt`Branches shown when opened`}>
            <div className="flex items-center gap-2 px-4 py-3">
              <span
                className="min-w-0 flex-1 truncate text-sm"
                data-testid="git-graph-settings-initial"
              >
                {settings.initialBranches
                  ? settings.initialBranches
                      .map((ref) => branches.find((branch) => branch.fullName === ref)?.name ?? ref)
                      .join(", ")
                  : gt`Show All`}
              </span>
              <Button
                variant="outline"
                size="xs"
                disabled={!selectedRefs}
                onClick={() => update({ initialBranches: selectedRefs })}
              >
                {gt`Use current selection`}
              </Button>
              <Button
                variant="ghost-muted"
                size="xs"
                disabled={!settings.initialBranches}
                onClick={() => update({ initialBranches: null })}
              >
                {gt`Show all`}
              </Button>
            </div>
          </Section>
          <Section title={gt`Remote Configuration`}>
            <GitGraphRemotesSection
              remotes={info?.remotes ?? []}
              hiddenRemotes={settings.hiddenRemotes}
              busy={busy}
              onToggleHidden={(name) =>
                update({
                  hiddenRemotes: settings.hiddenRemotes.includes(name)
                    ? settings.hiddenRemotes.filter((remote) => remote !== name)
                    : [...settings.hiddenRemotes, name],
                })
              }
              onRun={run}
            />
          </Section>
          <Section title={gt`Issue Linking`}>
            <GitGraphIssueLinkingSection settings={settings} onSave={update} />
          </Section>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}
