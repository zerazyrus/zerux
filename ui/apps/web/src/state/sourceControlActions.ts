import { msg, useMessages } from "gt-react";
import { useAtomValue } from "@effect/atom-react";
import type {
  AtomCommandFailure,
  AtomCommandResult,
  AtomCommandSuccess,
} from "@zerux/client-runtime/state/runtime";
import {
  VcsActionUnavailableError,
  type VcsActionOperation,
  type RunVcsStackedActionInput,
} from "@zerux/client-runtime/state/vcs";
import { AuthSourceControlWriteScope, EnvironmentAuthorizationError } from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type {
  SourceControlCloneProtocol,
  SourceControlProviderKind,
  SourceControlRepositoryVisibility,
} from "@zerux/contracts/sourceControl";
import * as Cause from "effect/Cause";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { readEnvironmentScope, useEnvironmentScope } from "./session";
import { sourceControlEnvironment } from "./sourceControl";
import { useAtomCommand } from "./use-atom-command";
import { vcsActionManager, vcsEnvironment } from "./vcs";
import { suggestAppAccessForRemote } from "../components/sourceControlAppAccessToast";

export type SourceControlActionKind = "init" | "pull" | "publishRepository" | "runStackedAction";

export interface SourceControlActionScope {
  readonly environmentId: EnvironmentId | null;
  readonly cwd: string | null;
}

interface SourceControlActionState<
  TArgs extends ReadonlyArray<unknown>,
  R extends AtomCommandResult<unknown, unknown>,
> {
  readonly isPending: boolean;
  readonly isAllowed: boolean;
  readonly error: unknown;
  readonly run: (
    ...args: TArgs
  ) => Promise<
    AtomCommandResult<
      AtomCommandSuccess<R>,
      AtomCommandFailure<R> | VcsActionUnavailableError | EnvironmentAuthorizationError
    >
  >;
  readonly resetError: () => void;
}

const ACTION_OPERATION = {
  init: "init",
  pull: "pull",
  publishRepository: "publish_repository",
  runStackedAction: "run_change_request",
} as const satisfies Record<SourceControlActionKind, VcsActionOperation>;

function useAction<
  TArgs extends ReadonlyArray<unknown>,
  R extends AtomCommandResult<unknown, unknown>,
>(input: {
  readonly kind: SourceControlActionKind;
  readonly label: string;
  readonly scope: SourceControlActionScope;
  readonly action: (...args: TArgs) => Promise<R>;
  readonly managedExternally?: boolean;
}): SourceControlActionState<TArgs, R> {
  const m = useMessages();
  const isAllowed = useEnvironmentScope(input.scope.environmentId, AuthSourceControlWriteScope);
  const operation = ACTION_OPERATION[input.kind];
  const state = useAtomValue(vcsActionManager.stateAtom(input.scope));
  const ownsState = state.operation === operation;

  const resetError = () => {
    vcsActionManager.resetError(appAtomRegistry, input.scope, operation);
  };

  const run = async (...args: TArgs) => {
    if (
      input.scope.environmentId === null ||
      !readEnvironmentScope(input.scope.environmentId, AuthSourceControlWriteScope)
    ) {
      return AsyncResult.failure<never, EnvironmentAuthorizationError>(
        Cause.fail(
          new EnvironmentAuthorizationError({
            requiredScope: AuthSourceControlWriteScope,
            message: m(msg("This connection cannot change source control.")),
          }),
        ),
      );
    }
    const execute = async (): Promise<
      AtomCommandResult<AtomCommandSuccess<R>, AtomCommandFailure<R>>
    > =>
      (await input.action(...args)) as AtomCommandResult<
        AtomCommandSuccess<R>,
        AtomCommandFailure<R>
      >;
    return input.managedExternally === true
      ? execute()
      : vcsActionManager.track(
          appAtomRegistry,
          input.scope,
          {
            operation,
            label: m(input.label),
          },
          execute,
        );
  };

  return {
    isAllowed,
    error: ownsState ? state.error : null,
    isPending: ownsState && state.isRunning,
    resetError,
    run,
  };
}

function resolveScope(scope: SourceControlActionScope) {
  if (scope.environmentId === null || scope.cwd === null) {
    return null;
  }
  return {
    environmentId: scope.environmentId,
    cwd: scope.cwd,
  };
}

export function useSourceControlActionRunning(
  scope: SourceControlActionScope,
  kinds: ReadonlyArray<SourceControlActionKind>,
): boolean {
  const state = useAtomValue(vcsActionManager.stateAtom(scope));
  return (
    state.isRunning &&
    state.operation !== null &&
    kinds.some((kind) => ACTION_OPERATION[kind] === state.operation)
  );
}

export function useVcsInitAction(scope: SourceControlActionScope) {
  const init = useAtomCommand(vcsEnvironment.init, { reportFailure: false });
  const action = async () => {
    const target = resolveScope(scope);
    if (target === null) {
      return AsyncResult.failure<never, VcsActionUnavailableError>(
        Cause.fail(
          new VcsActionUnavailableError({
            operation: "init",
            environmentId: scope.environmentId,
            cwd: scope.cwd,
          }),
        ),
      );
    }
    return init({
      environmentId: target.environmentId,
      input: { cwd: target.cwd },
    });
  };
  return useAction({ kind: "init", label: msg("Initializing repository"), scope, action });
}

export function useVcsPullAction(scope: SourceControlActionScope) {
  const pull = useAtomCommand(vcsEnvironment.pull, { reportFailure: false });
  const action = async () => {
    const target = resolveScope(scope);
    if (target === null) {
      return AsyncResult.failure<never, VcsActionUnavailableError>(
        Cause.fail(
          new VcsActionUnavailableError({
            operation: "pull",
            environmentId: scope.environmentId,
            cwd: scope.cwd,
          }),
        ),
      );
    }
    return pull({
      environmentId: target.environmentId,
      input: { cwd: target.cwd },
    });
  };
  return useAction({
    kind: "pull",
    label: msg("Pulling latest changes..."),
    scope,
    action,
  });
}

export function useGitStackedAction(scope: SourceControlActionScope) {
  const runStackedAction = useAtomCommand(vcsActionManager.runStackedAction(scope), {
    reportFailure: false,
  });

  const action = async (input: RunVcsStackedActionInput) => {
    if (resolveScope(scope) === null) {
      return AsyncResult.failure<never, VcsActionUnavailableError>(
        Cause.fail(
          new VcsActionUnavailableError({
            operation: "run_change_request",
            environmentId: scope.environmentId,
            cwd: scope.cwd,
          }),
        ),
      );
    }
    return runStackedAction(input);
  };

  return useAction({
    kind: "runStackedAction",
    label: msg("Running source control action"),
    scope,
    action,
    managedExternally: true,
  });
}

export function useSourceControlPublishRepositoryAction(scope: SourceControlActionScope) {
  const publishRepository = useAtomCommand(sourceControlEnvironment.publishRepository, {
    reportFailure: false,
  });
  const action = async (input: {
    provider: SourceControlProviderKind;
    repository: string;
    visibility: SourceControlRepositoryVisibility;
    expectedHost?: string;
    remoteName: string;
    protocol: SourceControlCloneProtocol;
  }) => {
    const target = resolveScope(scope);
    if (target === null) {
      return AsyncResult.failure<never, VcsActionUnavailableError>(
        Cause.fail(
          new VcsActionUnavailableError({
            operation: "publish_repository",
            environmentId: scope.environmentId,
            cwd: scope.cwd,
          }),
        ),
      );
    }
    const result = await publishRepository({
      environmentId: target.environmentId,
      input: {
        cwd: target.cwd,
        ...input,
      },
    });
    if (result._tag === "Success") {
      void suggestAppAccessForRemote(target.environmentId, result.value.remoteUrl);
    }
    return result;
  };
  return useAction({
    kind: "publishRepository",
    label: msg("Publishing repository"),
    scope,
    action,
  });
}
