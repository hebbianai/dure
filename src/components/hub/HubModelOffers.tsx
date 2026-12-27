// The press to go on with another model (#4621), for the phone's card of a
// stopped agent: what the desktop's card offers, made by the same hooks,
// whether or not that card is on screen. It draws nothing.
import { useEffect, useRef } from "react";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import type { GoOnWithModel } from "@/components/agents/chat/useGoOnWithModel";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import { useWorkGoOnWithModel } from "@/components/work/useWorkGoOnWithModel";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { useWorkFailureLimit } from "@/components/work/useWorkTurnRecovery";
import { useTerminalGoOn } from "@/components/work/WorkStoppedAgent";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedModel } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { matchedLimitReached, terminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { offerModel } from "@/lib/hub/modelOffers";
import { reportsQuotaGroups } from "@/lib/usage/quotaGroup";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Every agent its backend lists at a limit, where limits are per group of
 * models. Only the main window answers a phone. */
export function HubModelOffers() {
	const agents = useStore((state) => state.agents);
	const terminals = useAgentAttention((state) => state.recoveryLimits);
	const chats = useAgentAttention((state) => state.chatLimits);
	if (!isMainWindow()) return null;
	return agents.map((agent) => {
		if (!reportsQuotaGroups(agent.provider)) return null;
		const target = agentSessionWindowTarget(agent);
		if (target?.kind === "chat")
			return chats[agent.id] === undefined ? null : (
				<ChatOffer key={agent.id} agent={agent} profile={target.profile} />
			);
		return target && terminals[agent.id] ? <TerminalOffer key={agent.id} agent={agent} /> : null;
	});
}

function ChatOffer({ agent, profile }: { agent: Agent; profile: AgentStructuredInteractionProfileV1 }) {
	const session = useAgentChatSession(agent.id, profile);
	const failure = session.activeTurn
		? undefined
		: latestTurnFailure(session.page?.latestFailure, session.page?.rows);
	const { launchSelection } = useWorkChatComposerInputs(agent, session);
	const limit = useWorkFailureLimit(agent, failure, presentedModel(launchSelection?.presentation));
	useOffer(agent.id, useWorkGoOnWithModel(agent, launchSelection && limit, useGoOn(agent, failure?.itemId)));
	return null;
}

function TerminalOffer({ agent }: { agent: Agent }) {
	const { runtime } = useNativeAgentResponseState(agent);
	const reached = useAgentAttention((state) => state.recoveryLimits[agent.id]);
	const { launch } = useWorkLaunchSelection(agent);
	const failure = terminalTurnFailure(runtime, matchedLimitReached(runtime, reached));
	const limit = useWorkFailureLimit(agent, failure, launch?.loaded ? launch.model : null);
	useOffer(agent.id, useWorkGoOnWithModel(agent, limit, useTerminalGoOn(agent)));
	return null;
}

function useOffer(agentId: string, press: GoOnWithModel | undefined): void {
	const run = useRef(press?.run);
	run.current = press?.run;
	const { group, stop, model, name, moving, outcome } = press ?? {};
	useEffect(() => {
		if (group === undefined || stop === undefined || model === undefined || name === undefined) return;
		return offerModel(agentId, {
			offer: { group, stop, model, name, ...(moving && { moving }), ...(outcome && { failed: outcome }) },
			run: () => run.current?.(),
		});
	}, [agentId, group, stop, model, name, moving, outcome]);
}
