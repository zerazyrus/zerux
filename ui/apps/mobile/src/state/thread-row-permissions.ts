import { sessionDeniesScope } from "@zerux/client-runtime/state/session";
import {
  AuthOrchestrationOperateScope,
  sessionGrantsScope,
  type AuthSessionState,
} from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ServerConfig } from "@zerux/contracts/server";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import * as Atom from "effect/reactivity/Atom";

export interface ThreadRowPermissions {
  readonly canOperateThread: boolean;
  readonly triageOnly: boolean;
  /** The machine has Thread groups on and this connection may change its threads. */
  readonly canGroupThreads: boolean;
}

export const DEFAULT_THREAD_ROW_PERMISSIONS: ThreadRowPermissions = {
  canOperateThread: false,
  triageOnly: true,
  canGroupThreads: false,
};

function samePermissions(left: ThreadRowPermissions, right: ThreadRowPermissions): boolean {
  return (
    left.canOperateThread === right.canOperateThread &&
    left.triageOnly === right.triageOnly &&
    left.canGroupThreads === right.canGroupThreads
  );
}

function sessionHasOperateScope(result: AsyncResult.AsyncResult<AuthSessionState, unknown>) {
  const session = AsyncResult.getOrElse(result, () => null);
  return (
    result._tag !== "Failure" &&
    session !== null &&
    sessionGrantsScope(session, AuthOrchestrationOperateScope)
  );
}

export function createThreadRowPermissionsAtom(input: {
  readonly environmentIdsAtom: Atom.Atom<Iterable<EnvironmentId>>;
  readonly configsAtom: Atom.Atom<ReadonlyMap<EnvironmentId, ServerConfig>>;
  readonly sessionStateAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<AsyncResult.AsyncResult<AuthSessionState, unknown>>;
}): Atom.Atom<ReadonlyMap<EnvironmentId, ThreadRowPermissions>> {
  let previous = new Map<EnvironmentId, ThreadRowPermissions>();
  return Atom.make((get) => {
    const configs = get(input.configsAtom);
    const next = new Map<EnvironmentId, ThreadRowPermissions>();
    let changed = false;
    for (const environmentId of get(input.environmentIdsAtom)) {
      const session = get(input.sessionStateAtom(environmentId));
      const config = configs.get(environmentId);
      const canOperateThread = sessionHasOperateScope(session);
      // Until the host answers, only settle, snooze and their undo are offered: they can queue.
      const triageOnly =
        !sessionDeniesScope(session, AuthOrchestrationOperateScope) && !canOperateThread;
      const computed: ThreadRowPermissions = {
        canOperateThread,
        triageOnly,
        canGroupThreads: canOperateThread && config?.settings.threadGroupsEnabled === true,
      };
      const prior = previous.get(environmentId);
      if (prior !== undefined && samePermissions(prior, computed)) {
        next.set(environmentId, prior);
      } else {
        next.set(environmentId, computed);
        changed = true;
      }
    }
    if (changed || next.size !== previous.size) {
      previous = next;
    }
    return previous;
  }).pipe(Atom.withLabel("thread-row-permissions"));
}
