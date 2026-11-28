/**
 * Applying a setting a phone changed on one of this desktop's agents, such as
 * muting its notifications (#729).
 *
 * # One owner per setting
 *
 * Each kind is applied by the function the desktop's own menus call
 * (`setAgentNotificationsMuted` for the mute), so a setting changed from the
 * phone is saved, shown and honoured exactly like one changed here. The
 * table has one entry per kind in `HUB_AGENT_SETTING_KINDS`, so a new kind
 * without an owner here does not compile.
 */

import { setAgentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import type {
	HubAgentSetting,
	HubAgentSettingDispatch,
	HubAgentSettingKind,
	HubAgentSettingReply,
} from "@/lib/hub/agentSettingWire";
import { useStore } from "@/store";

const AGENT_SETTING_OWNERS: {
	readonly [Kind in HubAgentSettingKind]: (
		agentId: string,
		setting: Extract<HubAgentSetting, { kind: Kind }>,
	) => void;
} = {
	notifications_muted: (agentId, { muted }) =>
		setAgentNotificationsMuted(agentId, muted),
};

function applied({
	agent_id: agentId,
	setting,
}: HubAgentSettingDispatch): HubAgentSettingReply {
	if (!useStore.getState().agents.some((agent) => agent.id === agentId)) {
		return {
			applied: false,
			code: "agent_unknown",
			detail: "This computer has no such agent",
		};
	}
	AGENT_SETTING_OWNERS[setting.kind](agentId, setting);
	return { applied: true };
}

/** One phone request: apply it with its kind's owner, then report the answer. */
export async function answerHubAgentSetting(
	dispatch: HubAgentSettingDispatch,
	report: (requestId: string, reply: HubAgentSettingReply) => Promise<unknown>,
): Promise<void> {
	await report(dispatch.request_id, applied(dispatch));
}
