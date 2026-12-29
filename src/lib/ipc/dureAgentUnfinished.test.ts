import { describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	agentUnfinishedRefused,
	agentUnfinishedUnsupported,
	dismissAgentUnfinished,
	readAgentUnfinished,
} from "@/lib/ipc/dureAgentUnfinished";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const LOCAL_BACKEND_PROFILE = envelope.routeAuthority.profileId;

function okEnvelope(result: Record<string, unknown>) {
	return { ...envelope, result };
}

describe("dureAgentUnfinished", () => {
	it("parses ended, rested, and stopped entries with worktree, lastSentence, and unknown future fields", async () => {
		const invoke = vi.fn().mockResolvedValue(
			okEnvelope({
				schemaVersion: 1,
				unfinished: [
					{
						agentId: "agent-1",
						episode: "rest:term:ep1:1",
						trigger: "stopped",
						worktree: {
							uncommittedFiles: 4,
							unpushedCommits: 2,
							branch: "agent/auth",
							futureFlag: true,
						},
						lastSentence: "  Halfway through the refactor.  ",
						observedAtMs: 1234,
						futureField: "ignored",
					},
					{
						agentId: "agent-2",
						episode: "rest:chat:turn-3",
						trigger: "ended",
						cause: "no_completed_turn",
						worktree: { uncommittedFiles: 0, unpushedCommits: 0 },
						observedAtMs: 5678,
					},
				],
			}),
		);

		const map = await readAgentUnfinished(
			LOCAL_BACKEND_PROFILE,
			["agent-1", "agent-2", "agent-3"],
			invoke,
		);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_unfinished.list",
				body: { schemaVersion: 1, agentIds: ["agent-1", "agent-2", "agent-3"] },
			}),
		);
		expect(map.get("agent-1")).toEqual({
			agentId: "agent-1",
			episode: "rest:term:ep1:1",
			trigger: "stopped",
			worktree: {
				uncommittedFiles: 4,
				unpushedCommits: 2,
				branch: "agent/auth",
			},
			lastSentence: "Halfway through the refactor.",
			observedAtMs: 1234,
		});
		expect(map.get("agent-2")).toEqual({
			agentId: "agent-2",
			episode: "rest:chat:turn-3",
			trigger: "ended",
			cause: "no_completed_turn",
			observedAtMs: 5678,
		});
		expect(map.has("agent-3")).toBe(false);
	});

	it("skips unreadable, future-trigger, unrequested, and duplicate entries while keeping readable ones", async () => {
		const mixed = vi.fn().mockResolvedValue(
			okEnvelope({
				schemaVersion: 1,
				unfinished: [
					{
						agentId: "agent-future",
						episode: "rest:chat:0",
						trigger: "future_trigger_v2",
						observedAtMs: 1,
					},
					{
						agentId: "agent-other",
						episode: "rest:chat:0",
						trigger: "rested",
						observedAtMs: 1,
					},
					{
						agentId: "agent-1",
						episode: "rest:chat:0",
						trigger: "rested",
						observedAtMs: 10,
					},
					{
						agentId: "agent-1",
						episode: "rest:chat:1",
						trigger: "ended",
						observedAtMs: 20,
					},
				],
			}),
		);
		const map = await readAgentUnfinished(
			LOCAL_BACKEND_PROFILE,
			["agent-future", "agent-1"],
			mixed,
		);
		expect([...map.keys()]).toEqual(["agent-1"]);
		expect(map.get("agent-1")?.episode).toBe("rest:chat:0");

		const badTopLevel = vi
			.fn()
			.mockResolvedValue(okEnvelope({ schemaVersion: 2, unfinished: [] }));
		await expect(
			readAgentUnfinished(LOCAL_BACKEND_PROFILE, ["agent-1"], badTopLevel),
		).rejects.toBeInstanceOf(DureBackendRequestError);
	});

	it("sends dismiss requests and returns changed boolean", async () => {
		const invoke = vi.fn().mockResolvedValue(
			okEnvelope({
				schemaVersion: 1,
				dismissal: {
					agentId: "agent-1",
					episode: "rest:term:ep1:1",
					dismissedAtMs: 999,
				},
				changed: true,
			}),
		);
		const changed = await dismissAgentUnfinished(
			LOCAL_BACKEND_PROFILE,
			"agent-1",
			"rest:term:ep1:1",
			invoke,
		);
		expect(changed).toBe(true);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_unfinished.dismiss",
				body: {
					schemaVersion: 1,
					agentId: "agent-1",
					episode: "rest:term:ep1:1",
				},
			}),
		);
	});

	it("classifies missing capability and terminal operation refusals", () => {
		const missing = new DureBackendRequestError(
			"backend_transport_capability_missing",
			"missing",
			{ kind: "transport" },
			{ capability: "agent_unfinished.v1" },
		);
		expect(agentUnfinishedUnsupported(missing)).toBe(true);
		expect(agentUnfinishedRefused(missing)).toBe(false);

		const notFound = new DureBackendRequestError(
			"agent_unfinished_agent_not_found",
			"not found",
			{ kind: "operation", disposition: "terminal" },
		);
		expect(agentUnfinishedUnsupported(notFound)).toBe(false);
		expect(agentUnfinishedRefused(notFound)).toBe(true);
	});
});
