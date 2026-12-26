// What a person does with the change that waits for an agent's rest (#3902),
// beyond asking for one: take a part out, or apply it at once. The change a
// backend keeps is edited by one request (`transitionAgentRuntimeAtRest`). A
// terminal agent with no backend switch has this app's own intent instead,
// which its own runtime cancels and applies.

import { accountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import {
	type AgentWaitingChangeEdit,
	agentWaitingChange,
} from "@/lib/agents/agentRuntimeAtRest";
import { transitionAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeTransitionAction";
import { resolveTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	applyDeferredCredentialSwitchNow,
	cancelDeferredCredentialSwitch,
} from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import {
	getManagedCredentialSwitchTransition,
	withManagedCredentialSwitchTransition,
} from "@/lib/sessions/managed/managedCredentialSwitchTransition";

export interface WaitingChangeTarget {
	readonly agentId: string;
	/** The backend that owns the agent, for a surface that knows it: two
	 * computers' agents can share an ID. */
	readonly backendProfileId?: string;
}

export type WaitingChangePart = "account" | "settings" | "chat";

const WITHOUT: Record<WaitingChangePart, AgentWaitingChangeEdit> = {
	account: { account: "drop" },
	settings: { settings: "drop" },
	chat: { chat: "drop" },
};

/** Takes `part` out of the change that waits for the agent's rest. What else
 * waits stays, and the last part taken out removes the change. A change that
 * ended without applying is removed whole: only its cause was left to show.
 * False when nothing waited, and while this window sends a request for the
 * agent: the one that applies the change at once already ends it. */
export async function removeFromWaitingChange(
	target: WaitingChangeTarget,
	part: WaitingChangePart,
): Promise<boolean> {
	const { agentId, backendProfileId } = target;
	const change = agentWaitingChange(
		resolveTargetAgent(agentId, backendProfileId),
	);
	if (!change) return false;
	if (change.owner === "app") {
		return cancelDeferredCredentialSwitch(agentId, change.id);
	}
	if (getManagedCredentialSwitchTransition(agentId)) return false;
	await transitionAgentRuntimeAtRest({ ...target, edit: WITHOUT[part] });
	return true;
}

/** Applies the waiting change at once, with `edit` over it. One that ended
 * without applying is asked for again. The person confirmed that the agent's
 * work may end for it; an agent that came to rest meanwhile is not stopped. */
export function applyWaitingChangeNow(
	target: WaitingChangeTarget,
	edit: AgentWaitingChangeEdit = {},
): Promise<void> {
	const { agentId, backendProfileId } = target;
	const change = agentWaitingChange(
		resolveTargetAgent(agentId, backendProfileId),
	);
	if (change?.owner === "app") {
		return applyDeferredCredentialSwitchNow(agentId, change.id);
	}
	return withManagedCredentialSwitchTransition(agentId, async () => {
		try {
			await transitionAgentRuntimeAtRest({ ...target, edit, now: true });
		} catch (error) {
			throw change?.account
				? await accountSwitchFailure(agentId, change.account.id, error)
				: error;
		}
	});
}
