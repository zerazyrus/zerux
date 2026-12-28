import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@zerux/client-runtime/state/models";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import * as Atom from "effect/reactivity/Atom";
import { useGT, useMessages } from "gt-react";
import {
  formatHostedThreadLink,
  guessThreadLinkRef,
  threadLinkCandidates,
  type ThreadLink,
} from "@zerux/shared/threadLinks";
import { unknownThreadLinkLabel } from "@zerux/shared/threadLinksCopy";
import { useThreadRefs } from "../../state/entities";
import { readPreparedConnection } from "../../state/session";
import { useEnvironmentSaved } from "../../state/environments";
import { orchestrationEnvironment } from "../../state/orchestration";
import { useEnvironmentQuery } from "../../state/query";
import { environmentThreadShells } from "../../state/threads";
import { UnresolvedChip } from "../contextChipParts";
import { ThreadContextChip } from "../ThreadContextChip";
import { configuredHostedAppUrl } from "../../hostedAppUrl";

/** Origins whose thread routes show as chips: this page's, the hosted app's, the message's server's. */
export const threadLinkOrigins = (environmentId: EnvironmentId | null) => [
  window.location.origin,
  configuredHostedAppUrl(),
  ...(environmentId ? [readPreparedConnection(environmentId)?.httpBaseUrl ?? ""] : []),
];

const NO_THREAD_SHELL = Atom.make<EnvironmentThreadShell | null>(null);
const selectShellTitle = (shell: EnvironmentThreadShell | null) =>
  shell === null ? null : shell.title;
const selectShellProjectId = (shell: EnvironmentThreadShell | null) =>
  shell === null ? null : shell.projectId;

function useThreadLinkShellSummary(ref: ScopedThreadRef | null) {
  const shellAtom =
    ref === null ? NO_THREAD_SHELL : environmentThreadShells.quietThreadShellAtom(ref);
  const title = useAtomValue(shellAtom, selectShellTitle);
  const projectId = useAtomValue(shellAtom, selectShellProjectId);
  return title === null ? null : { title, projectId };
}

/** `label` is the link's written text; an autolink has none. */
export function MarkdownThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly link: ThreadLink;
  readonly label: string | null;
}) {
  const gt = useGT();
  const messages = useMessages();
  const candidates = threadLinkCandidates(props.link, props.environmentId);
  const writtenRef = candidates[0]!;
  const written = useThreadLinkShellSummary(writtenRef);
  const saved = useEnvironmentSaved(writtenRef.environmentId);
  const lookup = useEnvironmentQuery(
    written === null && saved
      ? orchestrationEnvironment.threadLinkMetadata({
          environmentId: writtenRef.environmentId,
          input: { threadIds: candidates.map((ref) => ref.threadId) },
        })
      : null,
  );
  const settled = lookup.isSuccess && !lookup.isPending;
  const target =
    written !== null
      ? { ref: writtenRef, metadata: written }
      : (candidates.flatMap((ref) => {
          const metadata = lookup.data?.[ref.threadId];
          return metadata ? [{ ref, metadata }] : [];
        })[0] ?? null);
  const missing = target === null && (settled || !saved);
  const guess = missing && props.link.environmentId === null;
  const refs = useThreadRefs(guess);
  const remoteRef = guess
    ? guessThreadLinkRef(
        props.link,
        refs.filter((ref) => ref.environmentId !== writtenRef.environmentId),
      )
    : null;
  const remote = useThreadLinkShellSummary(remoteRef);
  const resolved = target ?? (remoteRef && remote ? { ref: remoteRef, metadata: remote } : null);
  if (missing && resolved === null) {
    const unknown = unknownThreadLinkLabel(props.link, props.environmentId, messages);
    return <UnresolvedChip label={props.label ?? unknown} tooltip={unknown} />;
  }
  const ref = resolved?.ref ?? writtenRef;
  const title = resolved?.metadata.title.trim() || props.label || gt`Thread`;
  return (
    <ThreadContextChip
      record={{ ...ref, title }}
      projectId={resolved?.metadata.projectId ?? null}
      copyMarkdown={formatHostedThreadLink(ref, title, configuredHostedAppUrl())}
    />
  );
}
