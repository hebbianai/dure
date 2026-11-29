// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { dispatchCliAgentManagerChoice } from "./cliAgentManagerChoice";

const agent = (id: string, projectId = "catchtype") =>
	managedAgentFixture({ id, name: id, sessionId: `s-${id}`, projectId });

const dependencies = {
	isMainWindow: vi.fn(() => true),
	claim: vi.fn(async () => true),
	complete: vi.fn(
		async (_reqId: string, _result: unknown, _action: string) => undefined,
	),
	flush: vi.fn(async () => undefined),
};

async function request(
	params: Record<string, unknown>,
	action = "agents.manager-choice",
) {
	const handled = await dispatchCliAgentManagerChoice(
		{
			reqId: "manager-choice-test",
			action,
			params: { schemaVersion: 1, ...params },
		},
		dependencies,
	);
	return { handled, result: dependencies.complete.mock.lastCall?.[1] };
}

const managerChoiceOf = (agentId: string) =>
	useStore.getState().agents.find((entry) => entry.id === agentId)
		?.managerChoice;

beforeEach(() => {
	dependencies.isMainWindow.mockReset().mockReturnValue(true);
	dependencies.claim.mockReset().mockResolvedValue(true);
	dependencies.complete.mockClear();
	dependencies.flush.mockClear();
	useStore.setState({
		agents: [agent("lead"), agent("w1"), agent("w2"), agent("other", "dure")],
		layouts: {},
		spaces: [],
	});
});

describe("dure runs parent in the app", () => {
	it("puts the agents under the manager through the one owner, persists it and reports the display manager", async () => {
		const { result } = await request({
			agentIds: ["w1", "w2", "w1"],
			managerChoice: { agentId: "lead" },
		});
		expect(result).toEqual({
			ok: true,
			managerChoice: {
				schemaVersion: 1,
				managerChoice: { agentId: "lead" },
				agents: [
					{ agentId: "w1", manager: "lead", changed: true },
					{ agentId: "w2", manager: "lead", changed: true },
				],
				persisted: true,
			},
		});
		expect(managerChoiceOf("w1")).toEqual({ agentId: "lead" });
		expect(managerChoiceOf("w2")).toEqual({ agentId: "lead" });
		expect(dependencies.flush).toHaveBeenCalledOnce();

		const again = await request({
			agentIds: ["w1"],
			managerChoice: { agentId: "lead" },
		});
		expect(again.result).toMatchObject({
			managerChoice: { agents: [{ agentId: "w1", changed: false }] },
		});
	});

	it("puts an agent at the top level, also out from under the manager a person chose", async () => {
		await request({ agentIds: ["w1"], managerChoice: { agentId: "lead" } });
		const { result } = await request({
			agentIds: ["w1"],
			managerChoice: { topLevel: true },
		});
		expect(result).toMatchObject({
			ok: true,
			managerChoice: {
				managerChoice: { topLevel: true },
				agents: [{ agentId: "w1", manager: null, changed: true }],
			},
		});
		expect(managerChoiceOf("w1")).toEqual({ topLevel: true });
	});

	it("refuses what the row menu would not offer, and changes nothing", async () => {
		await request({ agentIds: ["w1"], managerChoice: { agentId: "lead" } });
		const agents = useStore.getState().agents;
		dependencies.flush.mockClear();
		for (const [agentIds, manager, code] of [
			[["gone"], "lead", "agent_not_found"],
			[["w2"], "gone", "manager_not_found"],
			[["w2"], "w2", "manager_is_moving"],
			[["w2"], "other", "manager_other_project"],
			[["lead"], "w1", "manager_below"],
		] as const) {
			const { result } = await request({
				agentIds,
				managerChoice: { agentId: manager },
			});
			expect(result).toMatchObject({ ok: false, error: { code } });
		}
		expect(useStore.getState().agents).toBe(agents);
		expect(dependencies.flush).not.toHaveBeenCalled();
	});

	it("refuses a malformed request", async () => {
		for (const params of [
			{ agentIds: [], managerChoice: { topLevel: true } },
			{ agentIds: "w1", managerChoice: { topLevel: true } },
			{ agentIds: [7], managerChoice: { topLevel: true } },
			{ agentIds: ["w1"], managerChoice: { topLevel: false } },
			{ agentIds: ["w1"] },
			{ schemaVersion: 2, agentIds: ["w1"], managerChoice: { topLevel: true } },
		]) {
			const { result } = await request(params);
			expect(result).toMatchObject({
				ok: false,
				error: { code: "invalid_request" },
			});
		}
		expect(managerChoiceOf("w1")).toBeUndefined();
	});

	it("leaves other actions and other windows alone", async () => {
		expect((await request({}, "agents.unopened.visibility")).handled).toBe(
			false,
		);
		dependencies.isMainWindow.mockReturnValue(false);
		const { handled } = await request({
			agentIds: ["w1"],
			managerChoice: { topLevel: true },
		});
		expect(handled).toBe(true);
		expect(dependencies.claim).not.toHaveBeenCalled();
		expect(dependencies.complete).not.toHaveBeenCalled();
		expect(managerChoiceOf("w1")).toBeUndefined();
	});
});
