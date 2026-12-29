import { useAtomValue } from "@effect/atom-react";

import { usePrimaryEnvironmentId } from "~/state/environments";
import { environmentServerConfigsAtom } from "~/state/server";

/** Whether the main server has the tasks, source control and SFTP tools. */
export function useDailyTools(): boolean {
  const environmentId = usePrimaryEnvironmentId();
  const configs = useAtomValue(environmentServerConfigsAtom);
  return environmentId !== null && configs.get(environmentId)?.dailyTools === true;
}
