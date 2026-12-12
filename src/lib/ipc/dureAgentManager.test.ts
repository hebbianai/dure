import { describe, expect, it, vi } from "vitest";
import {
	agentManagerUnsupported,
	chooseAgentManager,
	readAgentManagerLinks,
} from "@/lib/ipc/dureAgentManager";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const profileId = envelope.routeAuthority.profileId;
const answer = (result: unknown) => ({ ...envelope, result });
const missing = (capability: string) => ({
	code: "backend_transport_capability_missing",
	message: "missing",
	details: { capability },
});
const lead = { sessionId: "s-lead", workspaceId: "ws", leadAgentId: "lead" };

describe("readAgentManagerLinks", () => {
	it("reads each Agent's Run parent and recorded choice", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({
				schemaVersion: 1,
				links: [
					{ agentId: "worker-1", runParent: lead },
					{ agentId: "worker-2", managerChoice: { topLevel: true } },
					{
						agentId: "worker-3",
						runParent: { agentId: "lead" },
						managerChoice: { agentId: "other" },
					},
				],
				unread: ["worker-4"],
			}),
		);
		const read = await readAgentManagerLinks(
			profileId,
			["worker-1", "worker-2", "worker-3", "worker-4", "worker-5"],
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_manager.links",
			body: {
				schemaVersion: 1,
				agentIds: ["worker-1", "worker-2", "worker-3", "worker-4", "worker-5"],
			},
		});
		expect(read).toEqual({
			links: new Map([
				["worker-1", { runParent: lead }],
				["worker-2", { managerChoice: { topLevel: true } }],
				[
					"worker-3",
					{
						runParent: { agentId: "lead" },
						managerChoice: { agentId: "other" },
					},
				],
			]),
			unread: new Set(["worker-4"]),
			choices: true,
		});
	});

	it("answers with Run parents only from a backend that predates manager links", async () => {
		const invokeCommand = vi
			.fn()
			.mockRejectedValueOnce(missing("agent_manager.v1"))
			.mockResolvedValueOnce(
				answer({
					schemaVersion: 1,
					runParents: [{ agentId: "worker-1", runParent: lead }],
					unread: [],
				}),
			);
		const read = await readAgentManagerLinks(
			profileId,
			["worker-1"],
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[1][1]).toMatchObject({
			operation: "agent_spawn.parents",
		});
		expect(read).toEqual({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(),
			choices: false,
		});
	});

	it.each([
		["an Agent not asked about", { agentId: "stranger", runParent: lead }],
		["an Agent with no fact", { agentId: "worker-1" }],
		["an unknown field", { agentId: "worker-1", runParent: lead, extra: 1 }],
		[
			"a malformed choice",
			{ agentId: "worker-1", managerChoice: { topLevel: false } },
		],
	])("refuses an answer with %s", async (_label, entry) => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValue(
				answer({ schemaVersion: 1, links: [entry], unread: [] }),
			);
		await expect(
			readAgentManagerLinks(profileId, ["worker-1"], invokeCommand),
		).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
	});
});

describe("chooseAgentManager", () => {
	it("records a choice and checks the receipt names every Agent in order", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({
				schemaVersion: 1,
				managerChoice: { agentId: "lead" },
				agents: [
					{ agentId: "worker-1", changed: true },
					{ agentId: "worker-2", changed: false },
				],
			}),
		);
		await chooseAgentManager(
			profileId,
			["worker-1", "worker-2"],
			{ agentId: "lead" },
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_manager.choose",
			body: {
				schemaVersion: 1,
				agentIds: ["worker-1", "worker-2"],
				managerChoice: { agentId: "lead" },
			},
		});
		invokeCommand.mockResolvedValue(
			answer({
				schemaVersion: 1,
				managerChoice: { agentId: "lead" },
				agents: [{ agentId: "worker-2", changed: true }],
			}),
		);
		await expect(
			chooseAgentManager(
				profileId,
				["worker-1", "worker-2"],
				{ agentId: "lead" },
				invokeCommand,
			),
		).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
	});

	it("passes on the backend's refusal and names an older backend", async () => {
		const refusing = vi.fn().mockRejectedValue({
			code: "agent_manager_manager_below",
			message: "loop",
			details: { disposition: "terminal" },
		});
		await expect(
			chooseAgentManager(profileId, ["worker-1"], { topLevel: true }, refusing),
		).rejects.toMatchObject({
			code: "agent_manager_manager_below",
			failure: { kind: "operation", disposition: "terminal" },
		});
		const older = vi.fn().mockRejectedValue(missing("agent_manager.v1"));
		const error = await chooseAgentManager(
			profileId,
			["worker-1"],
			{ topLevel: true },
			older,
		).catch((reason: unknown) => reason);
		expect(agentManagerUnsupported(error)).toBe(true);
	});
});
