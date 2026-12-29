import {
  atomCommandFailureMessage,
  createEnvironmentRpcCommand,
  runAtomCommand,
} from "@zerux/client-runtime/state/runtime";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { DailyTool } from "@zerux/contracts/daily";
import { WS_METHODS } from "@zerux/contracts/rpc";

import { connectionAtomRuntime } from "~/connection/runtime";
import { appAtomRegistry } from "~/rpc/atomRegistry";

const dailyCall = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "environment-data:daily:call",
  tag: WS_METHODS.dailyCall,
});

/** As the server gets them: an absent property stays absent, an absent argument is null. */
const plain = (args: unknown[]): unknown[] => JSON.parse(JSON.stringify(args)) as unknown[];

/** Runs an action of one of the daily tools; a failure throws the server's words. */
export async function callDaily<Result>(
  environmentId: EnvironmentId,
  tool: DailyTool,
  action: string,
  ...args: unknown[]
): Promise<Result> {
  const result = await runAtomCommand(
    appAtomRegistry,
    dailyCall,
    { environmentId, input: { tool, action, args: plain(args) } },
    { reportFailure: false },
  );
  if (result._tag === "Success") return result.value as Result;
  throw new Error(atomCommandFailureMessage(result));
}

/** The words of a failed `callDaily`. */
export function failureText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
