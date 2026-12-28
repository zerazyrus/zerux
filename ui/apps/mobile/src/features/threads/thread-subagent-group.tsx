import { useAtomValue } from "@effect/atom-react";
import { useFormattingLocale } from "../../i18n/formattingLocale";
import * as DateTime from "effect/DateTime";
import { part, plural, useGT, useMessages } from "gt-react-native";
import { Pressable } from "react-native";
import { StackActions, useNavigation } from "@react-navigation/native";
import { scopeThreadRef } from "@zerux/client-runtime/environment";
import { isActiveSubagentStatus } from "@zerux/client-runtime/state/subagentRuntime";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { OrchestrationV2TurnItem } from "@zerux/contracts/orchestrationV2";
import { AppText as Text } from "../../components/ui/AppText";
import type { ThreadFeedEntry } from "@zerux/client-runtime/work-log/thread-feed";
import { environmentThreadDetails } from "../../state/threads";
import { subagentCardElapsed } from "./subagent-card-presentation";
import { SubagentProviderMark, useSubagentProvider } from "./SubagentRow";
import { SubagentStatusDot } from "./SubagentStatusDot";
import { resolveSubagentRowPresentation } from "./threadAgentsPresentation";
import { useVisibleElapsedClock } from "./use-visible-second-clock";
import { subagentThreadTarget } from "@zerux/client-runtime/state/thread-subagents";
import { WorkLogBlock, WorkLogIconSlot, WorkLogPressable } from "./work-log-layout";

import { useOpenThreadInspector } from "./thread-inspector-navigation";

type SubagentItem = Extract<OrchestrationV2TurnItem, { type: "subagent" }>;
function AgentMark({ environmentId, item }: { environmentId: EnvironmentId; item: SubagentItem }) {
  return <SubagentProviderMark provider={useSubagentProvider(environmentId, item)} size={16} />;
}

function AgentElapsed({ agent }: { agent: SubagentItem }) {
  const nowMs = useVisibleElapsedClock(
    isActiveSubagentStatus(agent.status) && agent.startedAt
      ? DateTime.toEpochMillis(agent.startedAt)
      : null,
  );
  const elapsed = subagentCardElapsed([agent], nowMs, useMessages(), useFormattingLocale());
  return elapsed ? (
    <Text className="text-xs tabular-nums text-foreground-muted">{elapsed}</Text>
  ) : null;
}

export function ThreadSubagentGroup(props: {
  readonly entry: Extract<ThreadFeedEntry, { type: "activity-group" }>;
  readonly onToggle: (groupId: string, anchorKey: string) => void;
  readonly environmentId: EnvironmentId;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigation = useNavigation();
  const openInspector = useOpenThreadInspector();
  const { agentToggle: toggle, activities } = props.entry;
  const members = activities.flatMap(({ projectedItem }) =>
    projectedItem.item.type === "subagent" ? [projectedItem.item] : [],
  );
  const liveAgents = useAtomValue(
    environmentThreadDetails.threadAtom(scopeThreadRef(props.environmentId, members[0]!.threadId)),
    (thread) => thread?.projection.subagents,
  );
  const agents = members.map((item) => {
    const live = liveAgents?.find((agent) => agent.id === item.subagentId);
    return {
      ...item,
      status: live?.status ?? item.status,
      startedAt: live?.startedAt ?? item.startedAt,
      completedAt: live?.completedAt ?? item.completedAt,
      result: live?.result ?? item.result,
      progress: live?.progress ?? item.progress,
    };
  });
  return (
    <WorkLogBlock continues={props.entry.continuesWorkLog}>
      {agents.map((agent) => {
        const presentation = resolveSubagentRowPresentation(agent, messages);
        const target = subagentThreadTarget(agent, props.environmentId);
        return (
          <WorkLogPressable
            key={agent.id}
            accessible
            accessibilityRole={target === null ? undefined : "link"}
            accessibilityHint={
              target === null ? gt`Provider-managed agent` : gt`Opens this agent's thread`
            }
            disabled={target === null}
            onPress={() => {
              if (target === null) return;
              if (
                openInspector(
                  { environmentId: props.environmentId, threadId: members[0]!.threadId },
                  {
                    type: "thread",
                    environmentId: target.environmentId,
                    threadId: target.threadId,
                  },
                )
              )
                return;
              navigation.dispatch(
                StackActions.push("Thread", {
                  environmentId: String(target.environmentId),
                  threadId: String(target.threadId),
                }),
              );
            }}
          >
            <WorkLogIconSlot>
              <AgentMark item={agent} environmentId={props.environmentId} />
            </WorkLogIconSlot>
            <Text
              numberOfLines={1}
              className="min-w-0 flex-1 font-zerux-medium text-sm text-foreground"
            >
              {presentation.title}
            </Text>
            <AgentElapsed agent={agent} />
            <Text className="text-xs text-foreground-muted">{presentation.statusLabel}</Text>
            <SubagentStatusDot tone={presentation.tone} placement="sheet" />
          </WorkLogPressable>
        );
      })}
      {toggle ? (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded: toggle.expanded }}
          accessibilityValue={{ text: toggle.summary }}
          onPress={() => props.onToggle(toggle.groupId, props.entry.id)}
          className="min-h-[44px] justify-center pl-8 active:opacity-70"
        >
          <Text className="text-sm text-foreground-muted">
            {toggle.expanded
              ? gt`Show less`
              : gt`${plural({ count: toggle.count }, { one: part`Show ${{ count: toggle.count }} more`, other: part`Show ${{ count: toggle.count }} more` })}`}
          </Text>
        </Pressable>
      ) : null}
    </WorkLogBlock>
  );
}
