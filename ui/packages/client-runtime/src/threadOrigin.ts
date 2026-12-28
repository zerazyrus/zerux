import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import {
  type OrchestrationV2AppThread,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2ThreadReference,
  sideChatContextThreadId,
} from "@zerux/contracts/orchestrationV2";

/** Where a thread came from, for the one link that leads back there. */
export type ThreadOrigin = {
  readonly kind: "side-chat" | "subagent" | "fork" | "launched";
  readonly ref: ScopedThreadRef;
  /** Its title when this thread started, for a client that cannot read it. */
  readonly title: string | null;
};

/** The thread `reference` names, which is in `environmentId` unless it names another. */
export function threadReferenceRef(
  reference: OrchestrationV2ThreadReference,
  environmentId: EnvironmentId,
): ScopedThreadRef {
  return {
    environmentId: reference.environmentId ?? environmentId,
    threadId: reference.threadId,
  };
}

/** The thread whose agent sent `message`. */
export function messageSenderReference(
  message: Pick<OrchestrationV2ConversationMessage, "senderThreadId">,
): OrchestrationV2ThreadReference | null {
  return message.senderThreadId === undefined ? null : { threadId: message.senderThreadId };
}

/** The closest origin wins: a fork of a side chat leads to the thread the side chat was about. */
export function resolveThreadOrigin(
  thread: Pick<OrchestrationV2AppThread, "lineage" | "forkedFrom"> & {
    readonly launchedFrom?: OrchestrationV2AppThread["launchedFrom"] | null;
  },
  environmentId: EnvironmentId,
): ThreadOrigin | null {
  const here = (
    kind: ThreadOrigin["kind"],
    threadId: ScopedThreadRef["threadId"],
  ): ThreadOrigin => ({ kind, ref: { environmentId, threadId }, title: null });
  const { lineage } = thread;
  const contextThreadId = sideChatContextThreadId(lineage);
  if (contextThreadId !== null) return here("side-chat", contextThreadId);
  if (lineage.relationshipToParent === "subagent" && lineage.parentThreadId !== null) {
    return here("subagent", lineage.parentThreadId);
  }
  const forkedThreadId =
    thread.forkedFrom?.type === "run" ? thread.forkedFrom.threadId : lineage.parentThreadId;
  if (forkedThreadId !== null) return here("fork", forkedThreadId);
  if (thread.launchedFrom != null) {
    return {
      kind: "launched",
      ref: threadReferenceRef(thread.launchedFrom, environmentId),
      title: thread.launchedFrom.title ?? null,
    };
  }
  return null;
}

/** Whether a notice's summary names something at this spot: in quotes, or as one of a list. */
const isListedName = (text: string, start: number, end: number) =>
  /(?:[:,] |[("])$/u.test(text.slice(0, start)) && /^(?:[,)"]|$)/u.test(text.slice(end));

/**
 * Cuts `text` around each thread it names, so the names can link, wherever they come in it. The
 * threads it does not name are left over.
 */
export function splitThreadNames(
  text: string,
  threads: ReadonlyArray<OrchestrationV2ThreadReference>,
): {
  readonly parts: ReadonlyArray<string | OrchestrationV2ThreadReference>;
  readonly unnamed: ReadonlyArray<OrchestrationV2ThreadReference>;
} {
  const names: Array<{ start: number; end: number; thread: OrchestrationV2ThreadReference }> = [];
  // Longest first, so a title that is part of a longer one cannot claim its place there.
  const byLength = [...threads].sort(
    (left, right) => (right.title?.length ?? 0) - (left.title?.length ?? 0),
  );
  for (const thread of byLength) {
    const title = thread.title ?? "";
    let start = title === "" ? -1 : text.indexOf(title);
    while (
      start !== -1 &&
      (!isListedName(text, start, start + title.length) ||
        names.some((name) => start < name.end && name.start < start + title.length))
    )
      start = text.indexOf(title, start + 1);
    if (start !== -1) names.push({ start, end: start + title.length, thread });
  }
  const parts: Array<string | OrchestrationV2ThreadReference> = [];
  let cursor = 0;
  for (const { start, end, thread } of names.sort((left, right) => left.start - right.start)) {
    parts.push(text.slice(cursor, start), thread);
    cursor = end;
  }
  parts.push(text.slice(cursor));
  return {
    parts,
    unnamed: threads.filter((thread) => !names.some((name) => name.thread === thread)),
  };
}
