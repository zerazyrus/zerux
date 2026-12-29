import { Download, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { cn } from "~/lib/utils";
import { failureText } from "../call";
import { Button } from "../ui/button";
import { IntegrationDetails } from "./integration-card";
import { pms, type PmsAgentSetup } from "./pms-api";
import { translate } from "./pms-i18n";

/** Installs the skill that tells every agent about `zerux pms`, even in a blank chat. */
export function PmsAgentSkillSetting() {
  const [setup, setSetup] = useState<PmsAgentSetup | null>(null);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- asks the server whether the skill is installed
  useEffect(() => {
    pms.agentSetup().then(setSetup, (failure: unknown) => setError(failureText(failure)));
  }, []);

  const install = () => {
    setInstalling(true);
    setError(null);
    pms
      .installSkill()
      .then(setSetup, (failure: unknown) => setError(failureText(failure)))
      .finally(() => setInstalling(false));
  };
  const installed = setup?.skill === "installed" || setup?.skill === "outdated";

  return (
    <IntegrationDetails>
      <div className="flex flex-wrap items-center gap-2">
        <p className="text-sm font-medium">
          {translate("agentSkill.title", "Agent skill")}{" "}
          <span className="font-mono text-xs text-muted-foreground">zerux-pms</span>
        </p>
        <span
          className={cn(
            "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium",
            setup === null
              ? "border-border bg-background text-muted-foreground"
              : installed
                ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                : "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300",
          )}
        >
          <span
            className={cn(
              "size-1.5 rounded-full",
              setup === null
                ? "bg-muted-foreground"
                : installed
                  ? "bg-emerald-500"
                  : "bg-amber-500",
            )}
          />
          {setup === null
            ? translate("agentSkill.checking", "Checking...")
            : installed
              ? translate("agentSkill.installed", "Installed")
              : translate("agentSkill.notInstalled", "Not installed")}
        </span>
        {setup !== null && setup.skill !== "installed" ? (
          <Button
            variant="outline"
            size="xs"
            className="ml-auto gap-1.5"
            disabled={installing}
            onClick={install}
          >
            {installing ? (
              <Loader2 className="size-3 animate-spin" />
            ) : (
              <Download className="size-3" />
            )}
            {installed
              ? translate("agentSkill.update", "Update")
              : translate("agentSkill.install", "Install")}
          </Button>
        ) : null}
      </div>
      <p className="text-xs text-muted-foreground">
        {translate(
          "agentSkill.hint",
          "Lets Claude, Codex, omp and other agents read and update PMS tickets and tasks with this account through the zerux pms command, even in a chat not started from a ticket. Replaces the /pms skill.",
        )}
      </p>
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
    </IntegrationDetails>
  );
}
