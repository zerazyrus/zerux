import { readPrimaryEnvironmentId } from "~/state/environments";
import { callDaily } from "../call";
import type { PmsApi } from "./pms-types";

export interface PmsAgentSetup {
  /** What agents type for this app's command: `zerux`, or its full path where that is another's. */
  readonly command: string;
  readonly skill: "installed" | "outdated" | "missing";
}

interface AgentApi {
  readonly agentSetup: () => Promise<PmsAgentSetup>;
  readonly installSkill: () => Promise<PmsAgentSetup>;
}

/** The PMS of this computer's server: each call is an action of its `pms` tool. */
export const pms = new Proxy({} as PmsApi & AgentApi, {
  get:
    (_, action: string) =>
    (...args: unknown[]) => {
      const environmentId = readPrimaryEnvironmentId();
      if (environmentId === null) return Promise.reject(new Error("Zerux is still starting."));
      return callDaily(environmentId, "pms", action, ...args);
    },
});
