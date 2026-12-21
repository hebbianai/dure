import { describe, expect, it, vi } from "vitest";
import {
	currentLead,
	finished,
	freezeNew,
	keepNew,
	readNew,
	recoverNew,
	type NewAnswer,
	type NewOffer,
	type NewResult,
} from "./newAgent";

const pending: NewResult = {
	schemaVersion: 1,
	receipt: null,
	place: null,
	conversation: null,
};
const completed: NewResult = {
	schemaVersion: 1,
	receipt: {
		state: "succeeded",
		plan: { agentId: "agent-one", request: { agentName: "fix-the-phone-2" } },
	},
	place: { kind: "no_project", path: "/home/demo/Dure/Agents/agent-one" },
	conversation: { conversation: "dm-one", seq: 1 },
};
const result = (value: NewResult): NewAnswer<NewResult> => ({
	hub_agent_spawn_version: 1,
	result: value,
});

describe("New attempt recovery", () => {
	it("keeps the key and every input across a lost response and an app restart", async () => {
		localStorage.clear();
		const draft = {
			hubId: "computer",
			note: "  Keep this exact note\n",
			place: { kind: "no_project" as const },
			model: "opus",
			effort: "high",
		};
		const attempt = freezeNew(draft, "one-key");
		keepNew(localStorage, { version: 1, draft, attempt });
		draft.note = "Later editing cannot change this attempt";
		const restored = readNew(localStorage)?.attempt;
		expect(restored).toEqual(attempt);
		if (!restored) throw new Error("attempt missing");
		const ports = {
			status: vi.fn(async () => result(pending)),
			start: vi.fn(async () => result(completed)),
		};
		await recoverNew(restored, ports);
		expect(ports.status).toHaveBeenCalledWith("computer", {
			schemaVersion: 1,
			idempotencyKey: "one-key",
			includeStart: true,
		});
		expect(ports.start).toHaveBeenCalledWith("computer", attempt.input);
		expect(attempt.input.note).toBe("  Keep this exact note\n");
	});
	it("opens the returned identity after commit without sending the note again", async () => {
		const attempt = freezeNew(
			{ hubId: "computer", note: "note", place: { kind: "no_project" } },
			"same",
		);
		const ports = {
			status: vi.fn(async () => result(completed)),
			start: vi.fn(),
		};
		expect(await recoverNew(attempt, ports)).toEqual(result(completed));
		expect(ports.start).not.toHaveBeenCalled();
	});
	it("restores a completed terminal start refusal without automatically sending again", async () => {
		localStorage.clear();
		const draft = {
			hubId: "computer",
			note: "note",
			place: { kind: "no_project" as const },
		};
		const refusal = {
			code: "agent_spawn_request_invalid",
			message: "Refused",
			disposition: "terminal" as const,
		};
		keepNew(localStorage, {
			version: 1,
			draft,
			attempt: { ...freezeNew(draft, "same"), refusal },
		});
		const restored = readNew(localStorage)!.attempt!;
		const ports = {
			status: vi.fn(async () => result(pending)),
			start: vi.fn(),
		};
		expect(await recoverNew(restored, ports)).toEqual({
			hub_agent_spawn_version: 1,
			error: refusal,
		});
		expect(ports.start).not.toHaveBeenCalled();
	});
	it("does not replay a note when its receipt requires recovery", async () => {
		const blocked = {
			...completed,
			receipt: {
				...completed.receipt!,
				state: "prompt_delivery_uncertain",
				recovery: { kind: "do_not_replay_prompt" },
			},
		};
		const ports = {
			status: vi.fn(async () => result(blocked)),
			start: vi.fn(),
		};
		const attempt = freezeNew(
			{ hubId: "computer", note: "note", place: { kind: "no_project" } },
			"same",
		);
		expect(finished(blocked)).toBe(false);
		expect(await recoverNew(attempt, ports)).toEqual(result(blocked));
		expect(ports.start).not.toHaveBeenCalled();
	});
	it("keeps a status transport failure unknown without issuing a new start", async () => {
		const ports = {
			status: vi.fn(async () => {
				throw new Error("offline");
			}),
			start: vi.fn(),
		};
		const attempt = freezeNew(
			{ hubId: "computer", note: "note", place: { kind: "no_project" } },
			"same",
		);
		await expect(recoverNew(attempt, ports)).rejects.toThrow("offline");
		expect(ports.start).not.toHaveBeenCalled();
	});
	it("requires a complete current-lead read before offering a move", () => {
		const offer = {
			agents: [
				{
					agentId: "lead",
					name: "Lead",
					projectId: "project",
					current: true,
					leads: true,
				},
			],
			truncated: false,
		} as NewOffer;
		expect(
			currentLead(offer, { kind: "project", projectId: "project" })?.agentId,
		).toBe("lead");
		expect(
			currentLead(
				{ ...offer, truncated: true },
				{ kind: "project", projectId: "project" },
			),
		).toBeUndefined();
		expect(currentLead(offer, { kind: "no_project" })).toBeUndefined();
		expect(
			currentLead(
				{
					...offer,
					agents: [
						...offer.agents,
						{ ...offer.agents[0]!, agentId: "another" },
					],
				},
				{ kind: "project", projectId: "project" },
			),
		).toBeUndefined();
	});
});
