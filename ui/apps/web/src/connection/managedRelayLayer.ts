import { DpopProof, ManagedRelay } from "@zerux/client-runtime/relay";
import { RelayWebClientId } from "@zerux/contracts/relay";
import * as Layer from "effect/Layer";

import { loadOrCreateProofKey } from "./relayDpop";

const layerRelayDpopSigner = DpopProof.layerSigner({
  keyStore: "indexed-db",
  loadOrCreateKey: loadOrCreateProofKey(),
});

export const layer = (relayUrl: string) =>
  ManagedRelay.layer({ relayUrl, clientId: RelayWebClientId }).pipe(
    Layer.provideMerge(layerRelayDpopSigner),
  );
