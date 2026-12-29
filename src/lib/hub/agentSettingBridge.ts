/**
 * Applying a setting a phone changed on one of this desktop's agents, such as
 * muting its notifications (#729) or keeping it on its account (#1329).
 *
 * # One owner per setting
 *
 * Each kind is applied by the function the desktop's own menus call
 * (`setAgentNotificationsMuted` for the mute, `writeAgentRecoveryPin` for the
 * pin, the stopped agent's card for going on with another model), so a
 * setting changed from the phone is saved, shown and honoured exactly like one
 * changed here. The table has one entry per kind of `HubAgentSetting`, so a
 * new kind without an owner here does not compile. An owner that fails, such as a pin whose backend does not answer,
 * is reported as not applied, and the phone may ask again.
 */

import { setAgentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { writeAgentRecoveryPin } from "@/lib/agents/agentRecoveryPin";
import { agentRecoveryBackendProfileId } from "@/lib/agents/agentRecoveryWaitRuntime";
import type {
	HubAgentSetting,
	HubAgentSettingDispatch,
	HubAgentSettingReply,
} from "@/lib/hub/agentSettingWire";
import { pressModelOffer } from "@/lib/hub/modelOffers";
import { errorMessage } from "@/lib/payloadGuards";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Settings owned by this desktop screen. Pull request following is answered
 * directly by the agent's backend phone hub (`agent_follow_pr.rs`). */
type ScreenAgentSetting = Exclude<HubAgentSetting, { kind: "follow_pull_request" }>;

/** Applies one kind; settles, or throws, once the setting holds. */
type AgentSettingOwner<Setting extends ScreenAgentSetting> = (
	agent: Agent,
	setting: Setting,
) => unknown;

const AGENT_SETTING_OWNERS: {
	readonly [Kind in ScreenAgentSetting["kind"]]: AgentSettingOwner<
		Extract<ScreenAgentSetting, { kind: Kind }>
	>;
} = {
	recovery_pinned: (agent, { pinned }) => {
		const profileId = agentRecoveryBackendProfileId(
			agent,
			useStore.getState().projects,
		);
		if (!profileId) throw new Error("This agent has no backend to keep it");
		return writeAgentRecoveryPin(profileId, agent.id, pinned);
	},
	notifications_muted: (agent, { muted }) =>
		setAgentNotificationsMuted(agent.id, muted),
	// Settles once pressed: the change may take longer than a phone waits, and
	// the agent's row says what comes of it while it stands at that stop.
	go_on_with_model: (agent, seen) => pressModelOffer(agent.id, seen),
};

async function applied({
	agent_id: agentId,
	setting,
}: HubAgentSettingDispatch): Promise<HubAgentSettingReply> {
	if (setting.kind === "follow_pull_request") {
		return {
			applied: false,
			code: "apply_failed",
			detail: "Pull request following is handled by the agent's backend",
		};
	}
	const agent = useStore.getState().agents.find(({ id }) => id === agentId);
	if (!agent) {
		return {
			applied: false,
			code: "agent_unknown",
			detail: "This computer has no such agent",
		};
	}
	// The table pairs each kind with its own setting; TypeScript cannot
	// follow that pairing through an index, so it is widened once here.
	const owner = AGENT_SETTING_OWNERS[setting.kind] as AgentSettingOwner<
		typeof setting
	>;
	try {
		await owner(agent, setting);
	} catch (error) {
		return { applied: false, code: "apply_failed", detail: errorMessage(error) };
	}
	return { applied: true };
}

/** One phone request: apply it with its kind's owner, then report the answer. */
export async function answerHubAgentSetting(
	dispatch: HubAgentSettingDispatch,
	report: (requestId: string, reply: HubAgentSettingReply) => Promise<unknown>,
): Promise<void> {
	await report(dispatch.request_id, await applied(dispatch));
}
