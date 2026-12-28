// The press to go on with another model (#4621), for the phone's card of a
// stopped agent: what the desktop's card offers, made by the same hooks,
// whether or not that card is on screen. It draws nothing.
import { useEffect, useRef } from "react";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import type { GoOnWithModel } from "@/components/agents/chat/useGoOnWithModel";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { useAgentsAtGroupLimit } from "@/components/hub/useAgentsAtGroupLimit";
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
import { forgetToldAgents, offerModel } from "@/lib/hub/modelOffers";
import { watchToldNotices } from "@/lib/work/scheduleNotice";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** Only the main window answers a phone. */
export function HubModelOffers() {
	const limited = useAgentsAtGroupLimit();
	useEffect(() => useAgentAttention.subscribe(({ displayStates }) => forgetToldAgents(displayStates)), []);
	useEffect(watchToldNotices, []);
	if (!isMainWindow()) return null;
	return limited.map(({ agent, target }) =>
		target.kind === "chat" ? (
			<ChatOffer key={agent.id} agent={agent} profile={target.profile} />
		) : (
			<TerminalOffer key={agent.id} agent={agent} />
		),
	);
}

function ChatOffer({ agent, profile }: { agent: Agent; profile: AgentStructuredInteractionProfileV1 }) {
	const session = useAgentChatSession(agent.id, profile);
	const failure = session.activeTurn
		? undefined
		: latestTurnFailure(session.page?.latestFailure, session.page?.rows);
	const { launchSelection } = useWorkChatComposerInputs(agent, session);
	const limit = useWorkFailureLimit(agent, failure, presentedModel(launchSelection?.presentation));
	useOffer(agent.id, useWorkGoOnWithModel(agent, launchSelection && limit, useGoOn(agent, failure?.itemId), true));
	return null;
}

function TerminalOffer({ agent }: { agent: Agent }) {
	const { runtime } = useNativeAgentResponseState(agent);
	const reached = useAgentAttention((state) => state.recoveryLimits[agent.id]);
	const waited = useAgentAttention((state) => state.waitedLimits[agent.id]);
	const { launch } = useWorkLaunchSelection(agent);
	const matched = matchedLimitReached(runtime, reached ?? waited);
	// A wait names its stop: a newer error is not that limit.
	const failure = reached || matched ? terminalTurnFailure(runtime, matched) : undefined;
	const limit = useWorkFailureLimit(agent, failure, launch?.loaded ? launch.model : null);
	useOffer(agent.id, useWorkGoOnWithModel(agent, limit, useTerminalGoOn(agent), true));
	return null;
}

function useOffer(agentId: string, press: GoOnWithModel | undefined): void {
	const run = useRef(press?.run);
	run.current = press?.run;
	// While something else replaces its runtime, there is nothing to press.
	const { group, stop, model, name, moving, outcome, wait } = (press?.blocked ? undefined : press) ?? {};
	const { after, told } = wait ?? {};
	useEffect(() => {
		if (group === undefined || stop === undefined || model === undefined || name === undefined) return;
		if (after !== undefined) return offerModel(agentId, { waits: { group, name, after, ...(told && { told }) } });
		return offerModel(agentId, {
			offer: { group, stop, model, name, ...(moving && { moving }), ...(outcome && { failed: outcome }) },
			run: () => run.current?.(),
		});
	}, [agentId, group, stop, model, name, moving, outcome, after, told]);
}
