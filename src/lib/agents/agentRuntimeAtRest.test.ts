import { describe, expect, it } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { DeferredCredentialSwitchIntentV1 } from "@/types";
import {
	agentChangeWaits,
	agentWaitingChange,
	launchSelectionWith,
	sameAgentRuntimeAtRest,
	waitingChangeAsks,
	waitingChangeRequest,
} from "./agentRuntimeAtRest";

const kept = (
	choice: AgentRuntimeAtRestV1["choice"],
	cause?: string,
): AgentRuntimeAtRestV1 => ({
	changeId: "change-1",
	askedRevision: 7,
	choice,
	askedAtMs: 1_000,
	deadlineMs: 2_000,
	...(cause !== undefined && { cause }),
});
const source = { model: "opus", effort: "high", permissionMode: "default" } as const;

describe("the change that waits for an agent's rest (#3902)", () => {
	it("is what the backend keeps: only the parts the person changed", () => {
		expect(
			agentWaitingChange({
				atRest: kept({
					account: { id: "work" },
					model: { id: null },
					interactionProfile: "structured_protocol",
				}),
			}),
		).toEqual({
			id: "change-1",
			owner: "backend",
			account: { id: "work" },
			model: { id: null },
			chat: true,
		});
	});

	it("still shows why one ended without applying, and that one no longer waits", () => {
		const agent = { atRest: kept({ effort: { id: "low" } }, "deadline_passed") };
		expect(agentWaitingChange(agent)?.cause).toBe("deadline_passed");
		expect(agentChangeWaits(agent)).toBe(false);
		expect(agentChangeWaits({ atRest: kept({ effort: { id: "low" } }) })).toBe(true);
	});

	it("is this app's own switch for a terminal agent with no backend switch", () => {
		const intent = {
			requestId: "request-1",
			targetCredentialId: "work",
			lastError: "account_missing",
		} as DeferredCredentialSwitchIntentV1;
		expect(agentWaitingChange({ pendingCredentialSwitch: intent })).toEqual({
			id: "request-1",
			owner: "app",
			account: { id: "work" },
			cause: "account_missing",
		});
	});

	it("is none for an agent that keeps nothing", () => {
		expect(agentWaitingChange({})).toBeUndefined();
		expect(agentWaitingChange(undefined)).toBeUndefined();
		expect(agentChangeWaits(undefined)).toBe(false);
	});

	it("shows the model and effort the agent will run with", () => {
		expect(
			launchSelectionWith({ model: { id: "sonnet" } }, source),
		).toEqual({ model: "sonnet", effort: "high", permissionMode: "default" });
		expect(launchSelectionWith({ effort: { id: null } }, source).effort).toBeNull();
		expect(launchSelectionWith(undefined, source)).toEqual(source);
	});

	it("compares two readings of one change by what they say", () => {
		const one = kept({ account: { id: "work" }, interactionProfile: "structured_protocol" });
		expect(sameAgentRuntimeAtRest(one, { ...one })).toBe(true);
		// The terminal took the account, and the same change keeps the move.
		expect(
			sameAgentRuntimeAtRest(one, kept({ interactionProfile: "structured_protocol" })),
		).toBe(false);
		expect(sameAgentRuntimeAtRest(one, { ...one, cause: "deadline_passed" })).toBe(false);
		expect(sameAgentRuntimeAtRest(undefined, undefined)).toBe(true);
		expect(sameAgentRuntimeAtRest(one, undefined)).toBe(false);
	});
});

describe("one request for everything that is to wait (#3902)", () => {
	const waiting = agentWaitingChange({
		atRest: kept({ account: { id: "work" }, model: { id: "sonnet" } }),
	});

	it("asks for the first change as it is", () => {
		const request = waitingChangeRequest(undefined, { account: { id: "work" } });
		expect(request).toEqual({
			targetInteractionProfile: "preserve",
			account: { id: "work" },
		});
		expect(waitingChangeAsks(request)).toBe(true);
	});

	it("sends a new pick with what already waits, and names the change it replaces", () => {
		const request = waitingChangeRequest(waiting, { chat: true });
		expect(request.targetInteractionProfile).toBe("structured_protocol");
		expect(request.account).toEqual({ id: "work" });
		expect(request.replaces).toBe("change-1");
		expect(request.targetLaunchSelectionUpdate?.(source)).toEqual({
			model: "sonnet",
			effort: "high",
			permissionMode: "default",
		});
	});

	it("lays a settings pick over the settings that wait", () => {
		const request = waitingChangeRequest(waiting, {
			settings: (base) => ({ ...base, effort: "low" }),
		});
		expect(request.targetLaunchSelectionUpdate?.(source)).toEqual({
			model: "sonnet",
			effort: "low",
			permissionMode: "default",
		});
	});

	it("takes one part out by building the request without it", () => {
		const request = waitingChangeRequest(waiting, { account: "drop" });
		expect(request.account).toBeUndefined();
		expect(request.targetLaunchSelectionUpdate?.(source).model).toBe("sonnet");
		expect(request.replaces).toBe("change-1");
	});

	it("asks for what the agent runs on once the last part is taken out", () => {
		const move = agentWaitingChange({
			atRest: kept({ interactionProfile: "structured_protocol" }),
		});
		const request = waitingChangeRequest(move, { chat: "drop" });
		expect(request).toEqual({
			targetInteractionProfile: "preserve",
			replaces: "change-1",
		});
		// It only removes the change it replaces.
		expect(waitingChangeAsks(request)).toBe(false);
	});

	it("is the whole waiting change when nothing is edited, as Apply now sends it", () => {
		const request = waitingChangeRequest(
			agentWaitingChange({
				atRest: kept({
					effort: { id: "low" },
					interactionProfile: "structured_protocol",
				}),
			}),
		);
		expect(request.targetInteractionProfile).toBe("structured_protocol");
		expect(request.account).toBeUndefined();
		expect(request.targetLaunchSelectionUpdate?.(source).effort).toBe("low");
	});

	it("does not carry on a change that ended: the new pick replaces it", () => {
		const ended = agentWaitingChange({
			atRest: kept(
				{ account: { id: "work" }, interactionProfile: "structured_protocol" },
				"credential_profile_not_found",
			),
		});
		expect(
			waitingChangeRequest(ended, { settings: (base) => ({ ...base, model: "haiku" }) }),
		).toMatchObject({
			targetInteractionProfile: "preserve",
			replaces: "change-1",
		});
		// Nothing of it is left to apply at once.
		expect(waitingChangeAsks(waitingChangeRequest(ended))).toBe(false);
	});

	it("never names a change this app keeps itself: the backend holds none", () => {
		const own = agentWaitingChange({
			pendingCredentialSwitch: {
				requestId: "request-1",
				targetCredentialId: "work",
			} as DeferredCredentialSwitchIntentV1,
		});
		expect(waitingChangeRequest(own, { chat: true })).toEqual({
			targetInteractionProfile: "structured_protocol",
		});
	});
});
