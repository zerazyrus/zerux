import { DpopProof, ManagedRelay } from "@zerux/client-runtime/relay";
import { RelayMobileClientId } from "@zerux/contracts/relay";
import * as Layer from "effect/Layer";

import { loadOrCreateProofKey } from "./relayDpop";

const layerRelayDpopSigner = DpopProof.layerSigner({
  keyStore: "expo-secure-store",
  loadOrCreateKey: loadOrCreateProofKey(),
});

export const layer = (relayUrl: string) =>
  ManagedRelay.layer({
    relayUrl,
    clientId: RelayMobileClientId,
  }).pipe(Layer.provideMerge(layerRelayDpopSigner));
