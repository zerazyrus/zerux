import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";

import { ZeruxProjectFile, ZERUX_PROJECT_FILE_SCHEMA_URL } from "@zerux/contracts/zeruxProjectFile";

import { fromLenientJson } from "./schemaJson.ts";

export const ZeruxProjectFileFromJson = fromLenientJson(ZeruxProjectFile);

const decodeZeruxProjectFile = Schema.decodeExit(ZeruxProjectFileFromJson);

export function parseZeruxProjectFile(contents: string): ZeruxProjectFile | null {
  const decoded = decodeZeruxProjectFile(contents);
  return Exit.isSuccess(decoded) ? decoded.value : null;
}

export function buildZeruxProjectFileJsonSchema(): Record<string, unknown> {
  const document = Schema.toJsonSchemaDocument(ZeruxProjectFile, { onExcessProperty: "error" });
  const jsonSchema: Record<string, unknown> = {
    $schema: "https://json-schema.org/draft/2020-12/schema",
    $id: ZERUX_PROJECT_FILE_SCHEMA_URL,
    ...document.schema,
  };
  if (document.definitions && Object.keys(document.definitions).length > 0) {
    jsonSchema.$defs = document.definitions;
  }
  return jsonSchema;
}
