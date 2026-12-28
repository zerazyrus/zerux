import { AuthOrchestrationOperateScope, type AuthSessionState } from "@zerux/contracts/auth";
import { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ServerConfig } from "@zerux/contracts/server";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import * as Atom from "effect/reactivity/Atom";
import * as AtomRegistry from "effect/reactivity/AtomRegistry";
import { describe, expect, it } from "vite-plus/test";

import {
  createThreadRowPermissionsAtom,
  DEFAULT_THREAD_ROW_PERMISSIONS,
} from "./thread-row-permissions";

const ENV_A = EnvironmentId.make("env-a");
const ENV_B = EnvironmentId.make("env-b");

function sessionState(scopes: ReadonlyArray<string>): AuthSessionState {
  return {
    authenticated: true,
    sessionId: "session-1",
    role: "client",
    scopes: [...scopes],
  } as unknown as AuthSessionState;
}

function serverConfig(): ServerConfig {
  return { settings: {} } as unknown as ServerConfig;
}

describe("createThreadRowPermissionsAtom", () => {
  it("derives operate and triage permissions with structural stability", () => {
    const registry = AtomRegistry.make();
    const environmentIds = Atom.make<ReadonlyArray<EnvironmentId>>([ENV_A, ENV_B]);
    const configs = Atom.make<ReadonlyMap<EnvironmentId, ServerConfig>>(new Map());
    const sessionA = Atom.make<AsyncResult.AsyncResult<AuthSessionState, unknown>>(
      AsyncResult.initial(),
    );
    const sessionB = Atom.make<AsyncResult.AsyncResult<AuthSessionState, unknown>>(
      AsyncResult.initial(),
    );

    const permissionsAtom = createThreadRowPermissionsAtom({
      environmentIdsAtom: environmentIds,
      configsAtom: configs,
      sessionStateAtom: (id) => (id === ENV_A ? sessionA : sessionB),
    });

    const initial = registry.get(permissionsAtom);
    expect(initial.get(ENV_A)).toEqual(DEFAULT_THREAD_ROW_PERMISSIONS);
    expect(initial.get(ENV_B)).toEqual(DEFAULT_THREAD_ROW_PERMISSIONS);

    // Re-emitting an equivalent config keeps the exact Map reference.
    registry.set(configs, new Map([[ENV_A, serverConfig()]]));
    expect(registry.get(permissionsAtom)).toBe(initial);

    // Granting operate on ENV_A updates ENV_A while preserving ENV_B's entry reference.
    const previousB = initial.get(ENV_B);
    registry.set(sessionA, AsyncResult.success(sessionState([AuthOrchestrationOperateScope])));
    registry.set(configs, new Map([[ENV_A, serverConfig()]]));

    const granted = registry.get(permissionsAtom);
    expect(granted).not.toBe(initial);
    expect(granted.get(ENV_A)).toEqual({
      canOperateThread: true,
      triageOnly: false,
      canGroupThreads: false,
    });
    expect(granted.get(ENV_B)).toBe(previousB);

    // Denying operate on ENV_B clears triageOnly (host answered without the scope).
    registry.set(sessionB, AsyncResult.success(sessionState([])));
    const deniedB = registry.get(permissionsAtom);
    expect(deniedB.get(ENV_B)).toEqual({
      canOperateThread: false,
      triageOnly: false,
      canGroupThreads: false,
    });
    expect(deniedB.get(ENV_A)).toBe(granted.get(ENV_A));
  });
});
