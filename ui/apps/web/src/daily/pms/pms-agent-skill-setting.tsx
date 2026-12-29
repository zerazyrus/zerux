import { useEffect, useState } from "react";

import { SettingsRow } from "~/components/settings/settingsLayout";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { Spinner } from "~/components/ui/spinner";
import { failureText } from "../call";
import { pms, type PmsAgentSetup } from "./pms-api";
import { pmsText } from "./pms-text";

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
    <SettingsRow
      title={
        <>
          {pmsText("Agent skill")}{" "}
          <code className="text-xs font-normal text-muted-foreground">zerux-pms</code>
        </>
      }
      description={pmsText(
        "Lets Claude, Codex, omp and other agents read and update PMS tickets and tasks with this account through the zerux pms command, even in a chat not started from a ticket. Replaces the /pms skill.",
      )}
      status={error ? <span className="text-destructive-foreground">{error}</span> : null}
      control={
        <>
          <Badge
            size="sm"
            variant={setup === null ? "secondary" : installed ? "success" : "warning"}
          >
            {setup === null
              ? pmsText("Checking...")
              : installed
                ? pmsText("Installed")
                : pmsText("Not installed")}
          </Badge>
          {setup !== null && setup.skill !== "installed" ? (
            <Button variant="outline" size="sm" disabled={installing} onClick={install}>
              {installing ? <Spinner aria-hidden /> : null}
              {installed ? pmsText("Update") : pmsText("Install")}
            </Button>
          ) : null}
        </>
      }
    />
  );
}
