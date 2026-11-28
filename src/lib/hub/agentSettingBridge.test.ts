import { beforeEach, describe, expect, it, vi } from "vitest";
import { answerHubAgentSetting } from "@/lib/hub/agentSettingBridge";
import type { HubAgentSettingDispatch } from "@/lib/hub/agentSettingWire";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const agent: Agent = {
	id: "agent-1",
	name: "codex-1",
	provider: "codex",
	projectId: "project-1",
	worktreePath: "/repo/.worktrees/codex-1",
	branch: "agent/codex-1",
	sessionId: "session-1",
	sessionKind: "pty",
};

function mute(agentId: string, muted: boolean): HubAgentSettingDispatch {
	return {
		request_id: "agent-setting-0",
		agent_id: agentId,
		setting: { kind: "notifications_muted", muted },
	};
}

describe("answerHubAgentSetting", () => {
	beforeEach(() => useStore.setState({ agents: [agent] }));

	it("mutes and unmutes through the desktop's own owner, then reports it applied", async () => {
		const report = vi.fn(async () => true);

		await answerHubAgentSetting(mute(agent.id, true), report);
		expect(useStore.getState().agents[0].notificationsMuted).toBe(true);
		expect(report).toHaveBeenLastCalledWith("agent-setting-0", { applied: true });

		await answerHubAgentSetting(mute(agent.id, false), report);
		expect(useStore.getState().agents[0]).toEqual(agent);
		expect(report).toHaveBeenLastCalledWith("agent-setting-0", { applied: true });
	});

	it("reports a value the agent already has as applied, so a retry is harmless", async () => {
		const report = vi.fn(async () => true);

		await answerHubAgentSetting(mute(agent.id, false), report);

		expect(report).toHaveBeenCalledWith("agent-setting-0", { applied: true });
		expect(useStore.getState().agents[0]).toBe(agent);
	});

	it("refuses an agent this desktop does not have and changes nothing", async () => {
		const report = vi.fn(async () => true);
		const before = useStore.getState().agents;

		await answerHubAgentSetting(mute("agent-gone", true), report);

		expect(report).toHaveBeenCalledWith("agent-setting-0", {
			applied: false,
			code: "agent_unknown",
			detail: "This computer has no such agent",
		});
		expect(useStore.getState().agents).toBe(before);
	});
});
