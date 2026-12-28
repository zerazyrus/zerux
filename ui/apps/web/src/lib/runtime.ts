import * as ManagedRuntime from "effect/ManagedRuntime";
import type * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Socket from "effect/socket/Socket";
import { layerRemoteHttpClient } from "@zerux/client-runtime/rpc";
import * as PrimaryEnvironmentHttpClient from "../environments/primary/httpClient";
import * as PrimaryEnvironmentHttpLayer from "../environments/primary/httpLayer";
import * as ManagedRelayLayer from "../connection/managedRelayLayer";
import * as Dpop from "../connection/relayDpop";

// No relay is configured; remote authorization still needs a relay client to resolve.
const UNCONFIGURED_RELAY_URL = "http://relay.invalid";

const layerHttpClient = layerRemoteHttpClient((input, init) => globalThis.fetch(input, init));

type RuntimeLayerSource =
  | typeof layerHttpClient
  | typeof Dpop.layer
  | typeof Socket.layerWebSocketConstructorGlobal
  | ReturnType<typeof ManagedRelayLayer.layer>;

// A ManagedRuntime keeps a failed build forever. Provide this layer directly where a later attempt
// must recover, such as after the desktop app had no address for its server yet.
const primaryHttpLayer = PrimaryEnvironmentHttpClient.layer.pipe(
  Layer.provide(PrimaryEnvironmentHttpLayer.layer),
);

const primaryHttpRuntime = ManagedRuntime.make(primaryHttpLayer);

export type PrimaryHttpEffectRunner = <A, E>(
  effect: Effect.Effect<A, E, PrimaryEnvironmentHttpClient.PrimaryEnvironmentHttpClient>,
) => Promise<A>;

const livePrimaryHttpRunner: PrimaryHttpEffectRunner = (effect) =>
  primaryHttpRuntime.runPromise(effect);

let primaryHttpRunner = livePrimaryHttpRunner;

export const runPrimaryHttp = <A, E>(
  effect: Effect.Effect<A, E, PrimaryEnvironmentHttpClient.PrimaryEnvironmentHttpClient>,
) => primaryHttpRunner(effect);

export function __setPrimaryHttpRunnerForTests(runner?: PrimaryHttpEffectRunner): void {
  primaryHttpRunner = runner ?? livePrimaryHttpRunner;
}

const layerRuntime = Layer.mergeAll(
  layerHttpClient,
  Dpop.layer,
  Socket.layerWebSocketConstructorGlobal,
  ManagedRelayLayer.layer(UNCONFIGURED_RELAY_URL).pipe(
    Layer.provide(Layer.mergeAll(layerHttpClient, Dpop.layer)),
  ),
);

export const runtime: ManagedRuntime.ManagedRuntime<
  Layer.Success<RuntimeLayerSource>,
  Layer.Error<RuntimeLayerSource>
> = ManagedRuntime.make(layerRuntime);

export const layer: Layer.Layer<
  Layer.Success<RuntimeLayerSource>,
  Layer.Error<RuntimeLayerSource>
> = Layer.effectContext(runtime.contextEffect);
