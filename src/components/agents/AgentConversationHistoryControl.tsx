import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
	type AgentConversationList,
	AgentConversationMenu,
	type AgentConversationTarget,
} from "@/components/agents/AgentConversationControls";
import { agentServerName } from "@/components/agents/useAgentRowFacts";
import { managedLiveConversationHistoryAvailable } from "@/lib/agents/agentConversationHistory";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import type { Conversation } from "@/lib/ipc";
import { endedRemoteAgentChoices } from "@/lib/sessions/launch/managedAgentFirstStart";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	launchManagedConversationTargetInSibling,
	ManagedConversationAlreadyActiveError,
	managedConversationLaunchFailureMessage,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { ManagedConversationUnlistedHolderError } from "@/lib/sessions/managed/managedConversationOwnership";
import { tellUnlistedConversationHolder } from "@/lib/sessions/managed/unlistedConversationHolder";
import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { subscribeConversationHistoryMenu } from "@/lib/workspace/pane/paneMenuSignals";
import { useStore } from "@/store";
import type { Agent, AgentActivity, Project } from "@/types";

export interface AgentConversationHistoryActionLease {
	readonly busy: boolean;
	/** The choice under way. */
	readonly choosing?: AgentConversationTarget;
	run(
		target: AgentConversationTarget,
		action: () => Promise<void>,
	): Promise<boolean>;
}

/** One history mutation lease owned by the Agent pane, above runtime-keyed
 * Native/Structured children. A child remount can project this lease but
 * cannot create a second launch authority. */
export function useAgentConversationHistoryActionLease(): AgentConversationHistoryActionLease {
	const choosing = useRef<AgentConversationTarget>(undefined);
	const [, setShown] = useState<AgentConversationTarget>();
	const run = useCallback(async (target: AgentConversationTarget, action: () => Promise<void>) => {
		const choose = (next: AgentConversationTarget | undefined) => {
			choosing.current = next;
			setShown(next);
		};
		if (choosing.current) return false;
		choose(target);
		try {
			await action();
			return true;
		} finally {
			choose(undefined);
		}
	}, []);
	return useMemo(
		() => ({
			get busy() {
				return choosing.current !== undefined;
			},
			get choosing() {
				return choosing.current;
			},
			run,
		}),
		[run],
	);
}

interface AgentConversationHistoryInput {
	actionLease: AgentConversationHistoryActionLease;
	activeConversationId: string | null;
	activity: AgentActivity;
	agent: Agent;
	binding: TerminalPaneBindingV1 | undefined;
	conversations: Conversation[] | null;
	mutationAllowed: boolean;
	mutationDisabledTitle: string;
	onError(error: unknown): void;
	/** Takes an ended Agent itself to the chosen conversation. */
	onSwitchExisting(target: AgentConversationTarget): Promise<void>;
	projectKind: Project["kind"] | undefined;
	resuming: boolean;
}

/** Which part of its history an ended Agent on a server can use. */
function onlyChoices(
	agent: Agent,
	{ own, others, fresh }: NonNullable<ReturnType<typeof endedRemoteAgentChoices>>,
): AgentConversationList["only"] {
	if (others) return fresh ? undefined : "conversations";
	if (fresh) return "fresh";
	return {
		own: (own && managedConversationId(agent)) || "",
		reason: t("agents.conversation.serverEnded", {
			server: agentServerName(useStore.getState(), agent),
		}),
	};
}

/** What an Agent's conversation history offers, wherever it opens: beside a
 * live Agent, which goes on, a chosen conversation starts through
 * `launchBeside`; an ended one is taken to it. One that another Agent holds
 * starts nothing: `showHolder` shows that Agent. Null when it offers none. */
export function agentConversationHistory({
	actionLease,
	activeConversationId,
	activity,
	agent,
	binding,
	conversations,
	launchBeside,
	mutationAllowed,
	mutationDisabledTitle,
	onError,
	onSwitchExisting,
	projectKind,
	resuming,
	showHolder,
}: AgentConversationHistoryInput & {
	launchBeside(target: AgentConversationTarget): Promise<void>;
	showHolder(agentId: string): void;
}): { live: boolean; list: AgentConversationList } | null {
	const live = managedLiveConversationHistoryAvailable({
		activity,
		binding,
		interactionProfile: agent.interactionProfile,
		projectKind,
		provider: agent.provider,
	});
	if (!live && activity !== "exited") return null;
	const exactResumeAvailable =
		activity === "exited" &&
		binding?.runtime === "hmux_managed_v1" &&
		binding.source === "local";
	const remote = live ? undefined : endedRemoteAgentChoices(agent);
	return {
		live,
		list: {
			// Where only its own can go on, that is the one to offer.
			activeConversationId:
				remote?.own && !remote.others ? null : activeConversationId,
			...(remote && { only: onlyChoices(agent, remote) }),
			choosing: actionLease.choosing,
			conversations,
			disabled:
				resuming ||
				actionLease.busy ||
				(!mutationAllowed && !exactResumeAvailable),
			disabledTitle: mutationDisabledTitle,
			freshDisabled: !mutationAllowed,
			onError: (error) =>
				onError(live ? managedConversationLaunchFailureMessage(error) : error),
			onSwitch: async (target) => {
				await actionLease.run(target, async () => {
					if (!mutationAllowed && (target.kind !== "id" || !exactResumeAvailable)) {
						throw new Error(mutationDisabledTitle);
					}
					try {
						await (live ? launchBeside(target) : onSwitchExisting(target));
					} catch (error) {
						if (error instanceof ManagedConversationAlreadyActiveError) {
							showHolder(error.agentId);
						} else if (error instanceof ManagedConversationUnlistedHolderError) {
							tellUnlistedConversationHolder(error, showHolder);
						} else throw error;
					}
				});
			},
		},
	};
}

export function AgentConversationHistoryControl({
	onLoad,
	paneDesktopId,
	panelId,
	...input
}: AgentConversationHistoryInput & {
	onLoad(): void;
	paneDesktopId: string | undefined;
	/** pane 톱바 ⋮의 "최근 작업" 항목이 이 메뉴를 신호로 연다. */
	panelId: string;
}) {
	const [open, setOpen] = useState(false);
	// controlled open은 Radix onOpenChange를 타지 않으므로 목록 로드도 신호
	// 핸들러가 직접 부른다. onLoad는 렌더마다 정체성이 바뀌어 ref로 고정.
	const onLoadRef = useRef(onLoad);
	onLoadRef.current = onLoad;
	useEffect(
		() =>
			subscribeConversationHistoryMenu(panelId, () => {
				setOpen(true);
				onLoadRef.current();
			}),
		[panelId],
	);
	const history = agentConversationHistory({
		...input,
		launchBeside: async (target) => {
			await launchManagedConversationTargetInSibling({
				sourceAgentId: input.agent.id,
				desktopId: paneDesktopId ?? useStore.getState().activeSpaceId,
				referencePanelId: panelId,
				target,
			});
		},
		showHolder: revealAgent,
	});
	if (!history) return null;

	return (
		<AgentConversationMenu
			{...history.list}
			{...(history.live && {
				freshLabel: t("agents.conversation.newInNewPane"),
				resumeLabel: t("common.continueInNewPane"),
				triggerTitle: t("agents.conversation.recentWorkNewPane"),
			})}
			hiddenTrigger
			onLoad={onLoad}
			onOpenChange={setOpen}
			open={open}
		/>
	);
}
