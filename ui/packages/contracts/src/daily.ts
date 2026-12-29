import * as Schema from "effect/Schema";

/** The tools behind `daily.call`. Each defines its own actions and their JSON. */
export const DailyTool = Schema.Literals(["pms", "gitGraph", "sftp", "changes"]);
export type DailyTool = typeof DailyTool.Type;

export const DailyCallInput = Schema.Struct({
  tool: DailyTool,
  action: Schema.String,
  args: Schema.Array(Schema.Unknown),
});
export type DailyCallInput = typeof DailyCallInput.Type;

/** What went wrong, in words for the user. */
export class DailyToolError extends Schema.TaggedError<DailyToolError>()("DailyToolError", {
  message: Schema.String,
}) {}
