import { beforeEach, describe, expect, it, vi } from "vitest";
import { answerHubAgentSetting } from "@/lib/hub/agentSettingBridge";
import type { HubAgentSettingDispatch } from "@/lib/hub/agentSettingWire";
import { offerModel } from "@/lib/hub/modelOffers";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const writeAgentRecoveryPin = vi.hoisted(() => vi.fn());
vi.mock("@/lib/agents/agentRecoveryPin", () => ({ writeAgentRecoveryPin }));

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
	beforeEach(() => {
		useStore.setState({ agents: [agent] });
		writeAgentRecoveryPin.mockReset();
	});

	it("mutes and unmutes through the desktop's own owner, then reports it applied", async () => {
		const report = vi.fn(async () => true);

		await answerHubAgentSetting(mute(agent.id, true), report);
		expect(useStore.getState().agents[0].notificationsMuted).toBe(true);
		expect(report).toHaveBeenLastCalledWith("agent-setting-0", { applied: true });

		await answerHubAgentSetting(mute(agent.id, false), report);
		expect(useStore.getState().agents[0]).toEqual({ ...agent, muteHeld: false });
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

	it("presses the model its row offers once, not again while the change is under way (#4621)", async () => {
		const run = vi.fn();
		const offer = { group: "Claude", stop: "turn-4", model: "neon", name: "Neon" };
		const report = vi.fn(async () => true);
		const press = () => answerHubAgentSetting({
			request_id: "agent-setting-0",
			agent_id: agent.id,
			setting: { kind: "go_on_with_model", stop: "turn-4", model: "neon" },
		}, report);
		const before = offerModel(agent.id, { offer, run });
		await press();
		const withdraw = offerModel(agent.id, { offer: { ...offer, moving: true }, run });
		// The offer it replaced is withdrawn late.
		before();
		await press();
		expect(run).toHaveBeenCalledOnce();
		expect(report.mock.calls).toEqual([
			["agent-setting-0", { applied: true }],
			["agent-setting-0", expect.objectContaining({ applied: false, code: "apply_failed" })],
		]);
		withdraw();
		await press();
		expect(report).toHaveBeenLastCalledWith("agent-setting-0", expect.objectContaining({ applied: false, code: "apply_failed" }));
	});

	describe("keeping an agent on its account", () => {
		const terminal = managedAgentFixture({
			id: "agent-pinned",
			provider: "claude",
			projectId: "project-1",
			sessionId: "session-pinned",
			runtimeBinding: managedBindingFixture({
				sessionId: "session-pinned",
				backendProfileId: "team",
			}),
		});
		const pin = (pinned: boolean): HubAgentSettingDispatch => ({
			request_id: "agent-setting-1",
			agent_id: terminal.id,
			setting: { kind: "recovery_pinned", pinned },
		});

		beforeEach(() =>
			useStore.setState({
				agents: [terminal],
				projects: [
					{
						id: "project-1",
						name: "Project",
						path: "/workspace",
						kind: "local",
						isRepo: true,
					},
				],
			}),
		);

		it("writes the pin on the agent's own backend, as its account menu does", async () => {
			writeAgentRecoveryPin.mockResolvedValue({
				agentId: terminal.id,
				pinned: true,
				pinnedAtMs: 10,
				kept: true,
			});
			const report = vi.fn(async () => true);

			await answerHubAgentSetting(pin(true), report);

			expect(writeAgentRecoveryPin).toHaveBeenCalledWith("team", terminal.id, true);
			expect(report).toHaveBeenCalledWith("agent-setting-1", { applied: true });
		});

		it("reports a pin its backend did not take as not applied, so the phone may ask again", async () => {
			writeAgentRecoveryPin.mockRejectedValue(new Error("backend unreachable"));
			const report = vi.fn(async () => true);

			await answerHubAgentSetting(pin(false), report);

			expect(report).toHaveBeenCalledWith("agent-setting-1", {
				applied: false,
				code: "apply_failed",
				detail: "backend unreachable",
			});
		});
	});

	it("refuses backend-owned pull request following if routed to the desktop screen", async () => {
		const report = vi.fn(async () => true);

		await answerHubAgentSetting(
			{
				request_id: "agent-setting-2",
				agent_id: agent.id,
				setting: { kind: "follow_pull_request", following: true },
			},
			report,
		);

		expect(report).toHaveBeenCalledWith("agent-setting-2", {
			applied: false,
			code: "apply_failed",
			detail: "Pull request following is handled by the agent's backend",
		});
	});
});
