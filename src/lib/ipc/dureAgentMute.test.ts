import { describe, expect, it, vi } from "vitest";
import {
	agentMuteRefused,
	agentMuteUnsupported,
	readAgentMutes,
	setAgentMute,
} from "@/lib/ipc/dureAgentMute";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const profileId = envelope.routeAuthority.profileId;
const answering = (result: unknown) =>
	vi.fn().mockResolvedValue({ ...envelope, result });
const mute = (agentId: string, muted: boolean) => ({ agentId, muted });

describe("readAgentMutes", () => {
	it("reads each Agent somebody set it for, and names no other", async () => {
		const backend = answering({
			schemaVersion: 1,
			mutes: [mute("agent-a", true), mute("agent-b", false)],
		});
		const read = await readAgentMutes(
			profileId,
			["agent-a", "agent-b", "agent-c"],
			backend,
		);
		expect(backend.mock.calls[0][1]).toMatchObject({
			operation: "agent_mute.list",
			body: { schemaVersion: 1, agentIds: ["agent-a", "agent-b", "agent-c"] },
		});
		expect(read).toEqual(
			new Map([
				["agent-a", true],
				["agent-b", false],
			]),
		);
	});

	it.each([
		["an Agent not asked about", mute("stranger", true)],
		["an Agent twice", mute("agent-a", false)],
		["a mute that is neither on nor off", { agentId: "agent-a", muted: 1 }],
		["an unknown field", { ...mute("agent-a", true), setAtMs: 1 }],
	])("refuses an answer with %s", async (_label, entry) => {
		const backend = answering({
			schemaVersion: 1,
			mutes: [mute("agent-a", true), entry],
		});
		await expect(
			readAgentMutes(profileId, ["agent-a"], backend),
		).rejects.toMatchObject({ code: "agent_mute_response_invalid" });
	});
});

describe("setAgentMute", () => {
	it("sends the change and answers with what the backend holds", async () => {
		const backend = answering({
			schemaVersion: 1,
			mute: mute("agent-a", true),
			changed: true,
		});
		await expect(
			setAgentMute(profileId, mute("agent-a", true), {}, backend),
		).resolves.toBe(true);
		const sent = { schemaVersion: 1, agentId: "agent-a", muted: true };
		expect(backend.mock.calls[0][1]).toMatchObject({
			operation: "agent_mute.set",
			body: sent,
		});
		expect(backend.mock.calls[0][1].body).toEqual(sent);
	});

	it("says which one it kept from before, which the backend may set aside", async () => {
		const backend = answering({
			schemaVersion: 1,
			mute: mute("agent-a", false),
			changed: false,
		});
		await expect(
			setAgentMute(
				profileId,
				mute("agent-a", true),
				{ initial: true },
				backend,
			),
		).resolves.toBe(false);
		expect(backend.mock.calls[0][1].body).toMatchObject({ initial: true });
	});

	it("refuses an answer about another Agent", async () => {
		const backend = answering({
			schemaVersion: 1,
			mute: mute("agent-b", true),
			changed: true,
		});
		await expect(
			setAgentMute(profileId, mute("agent-a", true), {}, backend),
		).rejects.toMatchObject({ code: "agent_mute_response_invalid" });
	});

	it("tells a refused Agent from an older backend and a lost connection", async () => {
		const failure = async (reason: unknown) => {
			const backend = vi.fn().mockRejectedValue(reason);
			const error = await setAgentMute(
				profileId,
				mute("agent-a", true),
				{},
				backend,
			).catch((caught: unknown) => caught);
			return [agentMuteRefused(error), agentMuteUnsupported(error)];
		};
		await expect(
			failure({
				code: "agent_mute_agent_not_found",
				message: "unknown",
				details: { disposition: "terminal" },
			}),
		).resolves.toEqual([true, false]);
		await expect(
			failure({
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "agent_mute.v1" },
			}),
		).resolves.toEqual([false, true]);
		await expect(
			failure({ code: "backend_transport_timeout", message: "timed out" }),
		).resolves.toEqual([false, false]);
	});
});
