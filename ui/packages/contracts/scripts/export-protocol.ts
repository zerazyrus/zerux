// Writes the WebSocket RPC protocol of `@zerux/contracts` as JSON Schema, for the Rust server:
//   pnpm --filter @zerux/contracts export:protocol
// One entry per method (payload, success or stream element, errors), sharing one `$defs`.
// The schemas describe the encoded (wire) form. Run again whenever the contracts change.
import { writeFileSync } from "node:fs";

import { MAX_KEYBINDINGS_COUNT, STATIC_KEYBINDING_COMMANDS } from "../src/keybindings.ts";
import { OrchestrationV2ShellStreamItemBase } from "../src/orchestrationV2.ts";
import { WsRpcGroup } from "../src/rpc.ts";
import {
  ENCODED_DEFAULT_SERVER_SETTINGS,
  LEGACY_PROJECT_OVERRIDE_KEYS,
  ProjectSettingsOverrides,
  SERVER_SETTINGS_DEFAULTS_DIGEST,
  SPARSE_NESTED_SETTINGS_KEYS,
} from "../src/settings.ts";
import {
  DEFAULT_KEYBINDINGS,
  DEFAULT_RESOLVED_KEYBINDINGS,
  KEYBINDINGS_DEFAULTS_DIGEST,
} from "../../shared/src/keybindings.ts";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as Schema from "effect/Schema";
import * as SchemaAST from "effect/SchemaAST";
import * as SchemaRepresentation from "effect/SchemaRepresentation";

type Method = { tag: string; stream: boolean; roots: Record<string, Schema.Top> };

// The compact-shell codec has no JSON Schema form. Zerux never asks for the compact form, and
// without its marker an item is the base union as written.
const FULL_FORM: Record<string, Schema.Top> = {
  "orchestration.subscribeShell": OrchestrationV2ShellStreamItemBase,
};

// Some results arrive as parsed JSON that is decoded in a second step (the optional ID table).
// Their encoded side is opaque, so describe the codec they decode to, which is the JSON sent.
const wire = (schema: Schema.Top): Schema.Top =>
  "to" in schema &&
  Schema.isSchema(schema.to) &&
  SchemaAST.toEncoded(schema.ast)._tag === "Declaration"
    ? schema.to
    : schema;

const methods: Method[] = [];
for (const [tag, rpc] of WsRpcGroup.requests) {
  const success = rpc.successSchema as Schema.Top;
  const stream = RpcSchema.isStreamSchema(success);
  methods.push({
    tag,
    stream,
    roots: {
      payload: rpc.payloadSchema as Schema.Top,
      success:
        FULL_FORM[tag] ??
        wire(stream ? (success as RpcSchema.Stream<Schema.Top, Schema.Top>).success : success),
      error: Schema.Union([
        rpc.errorSchema as Schema.Top,
        ...(stream ? [(success as RpcSchema.Stream<Schema.Top, Schema.Top>).error] : []),
      ]),
    },
  });
}

// Named schemas keep their name; unnamed objects and unions that repeat get a numbered one, so
// each shape is written once.
const SHARED: Record<string, true> = { Objects: true, Union: true, Arrays: true };
let unnamed = 0;
const asts = methods.flatMap((method) => Object.values(method.roots).map((schema) => schema.ast));
const document = SchemaRepresentation.toJsonSchemaMultiDocument(
  SchemaRepresentation.toRepresentations(asts as [never, ...never[]], {
    referencePolicy: ({ ast, occurrences, identifier }) =>
      identifier ?? (occurrences > 1 && SHARED[ast._tag] ? `Shared${++unnamed}` : undefined),
  }),
);

let index = 0;
const out = {
  dialect: document.dialect,
  $defs: document.definitions,
  methods: Object.fromEntries(
    methods.map((method) => [
      method.tag,
      {
        stream: method.stream,
        ...Object.fromEntries(
          Object.keys(method.roots).map((key) => [key, document.schemas[index++]]),
        ),
      },
    ]),
  ),
};

// The lists of turn items are an array of known rows, or one that may hold rows of a newer server.
// The server is checked against the first.
const knownRowsOnly = (_key: string, value: unknown) => {
  const forms = (value as { anyOf?: Array<{ type?: string }> } | null)?.anyOf;
  return forms?.length === 2 && forms.every((form) => form.type === "array") ? forms[0] : value;
};

const target = process.argv[2];
if (!target) throw new Error("usage: export-protocol.ts <out.json>");
writeFileSync(target, `${JSON.stringify(out, knownRowsOnly, 1)}\n`);
console.log(
  `${methods.length} methods, ${Object.keys(out.$defs).length} shared definitions -> ${target}`,
);

// The defaults the UI compiles in, which the server stores and sends settings and shortcuts
// against. The digests gate the sparse and overrides-only wire forms: the UI sends its own, and
// the server answers in those forms only when they equal these.
const defaults = {
  settings: {
    defaults: ENCODED_DEFAULT_SERVER_SETTINGS,
    nestedKeys: [...SPARSE_NESTED_SETTINGS_KEYS].sort(),
    legacyKeys: [...LEGACY_PROJECT_OVERRIDE_KEYS],
    projectOverrideKeys: Object.keys(ProjectSettingsOverrides.fields),
    digest: SERVER_SETTINGS_DEFAULTS_DIGEST,
  },
  keybindings: {
    maxCount: MAX_KEYBINDINGS_COUNT,
    commands: STATIC_KEYBINDING_COMMANDS,
    defaults: DEFAULT_KEYBINDINGS,
    resolved: DEFAULT_RESOLVED_KEYBINDINGS,
    digest: KEYBINDINGS_DEFAULTS_DIGEST,
  },
};
const defaultsTarget = target.replace(/[^/]*$/, "defaults.json");
writeFileSync(defaultsTarget, `${JSON.stringify(defaults, null, 1)}\n`);
console.log(`defaults -> ${defaultsTarget}`);
