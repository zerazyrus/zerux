import { describe, expect, it } from "vite-plus/test";
import {
  ZERUX_MCP_TOOL_NAMES,
  resolveZeruxMcpSummaryAction,
  resolveZeruxMcpToolPresentation,
} from "./zeruxMcpToolPresentation.ts";

describe("resolveZeruxMcpToolPresentation", () => {
  it("recognizes every Zerux tool across provider prefixes and completion suffixes", () => {
    for (const tool of ZERUX_MCP_TOOL_NAMES) {
      const presentation = resolveZeruxMcpToolPresentation(tool);
      for (const prefix of [
        "mcp__zerux__",
        "Zerux.",
        "zerux.",
        "zerux-direct.",
        "mcp__zerux_direct__",
        "zerux/",
        "zerux:",
        "mcp_zerux_",
        "Zerux ",
        "zerux · ",
      ]) {
        expect(resolveZeruxMcpToolPresentation(`${prefix}${tool} completed`), tool).toEqual(
          presentation,
        );
      }
      expect(resolveZeruxMcpToolPresentation(`mcp__another-server__${tool}`), tool).toBeNull();
    }
  });
});

describe("resolveZeruxMcpSummaryAction", () => {
  it("summarizes an action tool by the action each call ran", () => {
    expect(resolveZeruxMcpSummaryAction("mcp__zerux__zerux_queue", { action: "list" })).toBe(
      "queue-list",
    );
    expect(resolveZeruxMcpSummaryAction("zerux_queue", { action: "edit" })).toBe("queue-edit");
    expect(resolveZeruxMcpSummaryAction("zerux_thread_transfer", { action: "status" })).toBe(
      "thread-transfers",
    );
    expect(resolveZeruxMcpSummaryAction("zerux_thread_configure", {})).toBe("thread-configuration");
    expect(
      resolveZeruxMcpSummaryAction("zerux_thread_configure", {
        toolName: "zerux_thread_configure",
        args: { modelSelection: { provider: "codex", model: "gpt-5" } },
      }),
    ).toBe("thread-configure");
    expect(resolveZeruxMcpSummaryAction("schedule_task", { scheduledTaskId: "task-1" })).toBe(
      "schedule-update",
    );
    expect(resolveZeruxMcpSummaryAction("delegate_task", { task: "x" })).toBe("delegate");
  });
});
