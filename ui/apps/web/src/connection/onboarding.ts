import { ConnectionOnboarding } from "@zerux/client-runtime/connection";
import {
  createAtomCommandScheduler,
  createRuntimeCommand,
} from "@zerux/client-runtime/state/runtime";
import * as Effect from "effect/Effect";

import { connectionAtomRuntime } from "./runtime";

export const connectPairing = createRuntimeCommand(connectionAtomRuntime, {
  label: "web:connection:connect-pairing",
  scheduler: createAtomCommandScheduler(),
  concurrency: { mode: "serial", key: () => "pairing" },
  execute: (input: ConnectionOnboarding.PairingConnectionInput) =>
    ConnectionOnboarding.ConnectionOnboarding.pipe(
      Effect.flatMap((onboarding) => onboarding.registerPairing(input)),
    ),
});
