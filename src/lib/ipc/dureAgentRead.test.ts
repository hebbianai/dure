import { describe, expect, it, vi } from "vitest";
import {
	agentReadRefused,
	agentReadUnsupported,
	markAgentRead,
	readAgentReadMarks,
} from "@/lib/ipc/dureAgentRead";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const profileId = envelope.routeAuthority.profileId;
const answer = (result: unknown) => ({ ...envelope, result });
const mark = (agentId: string, terminalEpoch: string, readThrough: number) => ({
	agentId,
	terminalEpoch,
	readThrough,
});

describe("readAgentReadMarks", () => {
	it("reads each Agent's marks by count, and an Agent with none as none", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({
				schemaVersion: 1,
				marks: [
					mark("agent-a", "terminal-1", 3),
					mark("agent-a", "terminal-2", 1),
					mark("agent-b", "session-b:timeline-1", 4),
				],
			}),
		);
		const read = await readAgentReadMarks(
			profileId,
			["agent-a", "agent-b", "agent-c"],
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_read.marks",
			body: { schemaVersion: 1, agentIds: ["agent-a", "agent-b", "agent-c"] },
		});
		expect(read).toEqual(
			new Map([
				["agent-a", { "terminal-1": 3, "terminal-2": 1 }],
				["agent-b", { "session-b:timeline-1": 4 }],
				["agent-c", {}],
			]),
		);
	});

	it.each([
		["an Agent not asked about", mark("stranger", "terminal-1", 1)],
		["a count twice", mark("agent-a", "terminal-1", 2)],
		["an unnamed count", mark("agent-a", "", 1)],
		["a turn that is not a whole number", mark("agent-a", "terminal-2", 1.5)],
		["an unknown field", { ...mark("agent-a", "terminal-2", 1), readAtMs: 1 }],
	])("refuses an answer with %s", async (_label, entry) => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({ schemaVersion: 1, marks: [mark("agent-a", "terminal-1", 1), entry] }),
		);
		await expect(
			readAgentReadMarks(profileId, ["agent-a"], invokeCommand),
		).rejects.toMatchObject({ code: "agent_read_response_invalid" });
	});
});

describe("markAgentRead", () => {
	it("raises a mark and answers with the mark the backend holds", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({ schemaVersion: 1, mark: mark("agent-a", "terminal-1", 5), changed: false }),
		);
		await expect(
			markAgentRead(profileId, mark("agent-a", "terminal-1", 3), invokeCommand),
		).resolves.toEqual(mark("agent-a", "terminal-1", 5));
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_read.mark",
			body: {
				schemaVersion: 1,
				agentId: "agent-a",
				terminalEpoch: "terminal-1",
				readThrough: 3,
			},
		});
		// The backend holds a mark to the turns the Agent finished.
		invokeCommand.mockResolvedValue(
			answer({ schemaVersion: 1, mark: mark("agent-a", "terminal-1", 2), changed: true }),
		);
		await expect(
			markAgentRead(profileId, mark("agent-a", "terminal-1", 3), invokeCommand),
		).resolves.toEqual(mark("agent-a", "terminal-1", 2));
		// A mark of another count is not answering this one.
		invokeCommand.mockResolvedValue(
			answer({ schemaVersion: 1, mark: mark("agent-a", "terminal-2", 3), changed: true }),
		);
		await expect(
			markAgentRead(profileId, mark("agent-a", "terminal-1", 3), invokeCommand),
		).rejects.toMatchObject({ code: "agent_read_response_invalid" });
	});

	it("names a refused Agent and an older backend", async () => {
		const refusing = vi.fn().mockRejectedValue({
			code: "agent_read_agent_not_found",
			message: "unknown",
			details: { disposition: "terminal" },
		});
		const refusal = await markAgentRead(
			profileId,
			mark("agent-a", "terminal-1", 1),
			refusing,
		).catch((reason: unknown) => reason);
		expect(agentReadRefused(refusal)).toBe(true);
		expect(agentReadUnsupported(refusal)).toBe(false);
		// An Agent it runs no runtime of has no turns it can count.
		const uncounted = await markAgentRead(
			profileId,
			mark("agent-a", "terminal-1", 1),
			vi.fn().mockRejectedValue({
				code: "agent_read_turns_uncounted",
				message: "uncounted",
				details: { disposition: "terminal" },
			}),
		).catch((reason: unknown) => reason);
		expect(agentReadRefused(uncounted)).toBe(true);
		const older = vi.fn().mockRejectedValue({
			code: "backend_transport_capability_missing",
			message: "missing",
			details: { capability: "agent_read.v1" },
		});
		const missing = await markAgentRead(
			profileId,
			mark("agent-a", "terminal-1", 1),
			older,
		).catch((reason: unknown) => reason);
		expect(agentReadUnsupported(missing)).toBe(true);
	});
});
