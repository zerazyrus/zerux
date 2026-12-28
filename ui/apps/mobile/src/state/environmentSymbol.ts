import { useAtomValue } from "@effect/atom-react";
import { environmentSymbol } from "@zerux/client-runtime/machine-symbols";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";

import { environmentPresentations } from "./presentation";

/** The machine icon of an environment, for every menu that lists environments. */
export function useEnvironmentSymbol() {
  const presentations = useAtomValue(environmentPresentations.presentationsAtom);
  return (environmentId: EnvironmentId) => environmentSymbol(presentations, environmentId);
}
