import { describe, expect, it } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { DeferredCredentialSwitchIntentV1 } from "@/types";
import {
	AT_REST_CAPABILITY,
	agentChangeWaits,
	agentWaitingChange,
	backendWaitsForRest,
	launchSelectionWith,
	pendingAccountSwitch,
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

	it("keeps a move to another provider alone, and any other choice takes its place (#2857)", () => {
		const moveTo = { provider: "codex", account: { id: "codex-work" } } as const;
		const change = agentWaitingChange({
			atRest: kept({ moveTo: { providerId: "codex", account: { id: "codex-work" } } }),
		});
		expect(change).toEqual({ id: "change-1", owner: "backend", moveTo });
		// Applied now, it is the whole change; a model is asked for without it.
		expect(waitingChangeRequest(change, {}, true)).toEqual({
			targetInteractionProfile: "preserve",
			moveTo,
			replaces: "change-1",
		});
		const model = waitingChangeRequest(change, { settings: (base) => ({ ...base, model: "opus" }) });
		expect(model.moveTo).toBeUndefined();
		expect(model.replaces).toBe("change-1");
		const taken = waitingChangeRequest(change, { moveTo: "drop" });
		expect(taken).toEqual({ targetInteractionProfile: "preserve", replaces: "change-1" });
		expect(waitingChangeAsks(taken)).toBe(false);
		// The move takes the place of a model that waited.
		expect(
			waitingChangeRequest(agentWaitingChange({ atRest: kept({ model: { id: "opus" } }) }), { moveTo }),
		).toEqual({ targetInteractionProfile: "preserve", moveTo, replaces: "change-1" });
		expect(pendingAccountSwitch({ atRest: kept({ moveTo: { providerId: "codex", account: { id: null } } }) })).toBeUndefined();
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

	it("is not a switch this app saved for a backend before the update: that one is on its way there", () => {
		const saved = {
			requestId: "request-1",
			targetCredentialId: "work",
			sourceSelectionRevision: 7,
		} as DeferredCredentialSwitchIntentV1;
		expect(agentWaitingChange({ pendingCredentialSwitch: saved })).toBeUndefined();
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

describe("the account switch that waits, as the account control and the phone draw it", () => {
	it("is the account a waiting change names, the provider's own login included", () => {
		expect(
			pendingAccountSwitch({
				atRest: kept({ account: { id: "work" }, model: { id: "sonnet" } }),
			}),
		).toEqual({ requestId: "change-1", targetCredentialId: "work" });
		expect(
			pendingAccountSwitch({ atRest: kept({ account: { id: null } }) })
				?.targetCredentialId,
		).toBeNull();
	});

	it("carries why the switch ended without applying", () => {
		expect(
			pendingAccountSwitch({
				atRest: kept({ account: { id: "work" } }, "deadline_passed"),
			}),
		).toEqual({
			requestId: "change-1",
			targetCredentialId: "work",
			lastError: "deadline_passed",
		});
	});

	it("is none for a model, an effort or a move into Chat that keeps the account", () => {
		expect(
			pendingAccountSwitch({
				atRest: kept({
					model: { id: "sonnet" },
					interactionProfile: "structured_protocol",
				}),
			}),
		).toBeUndefined();
		expect(pendingAccountSwitch({})).toBeUndefined();
	});

	it("is this app's own switch for an agent with no backend switch", () => {
		const own = {
			requestId: "request-1",
			targetCredentialId: null,
		} as DeferredCredentialSwitchIntentV1;
		expect(pendingAccountSwitch({ pendingCredentialSwitch: own })).toEqual({
			requestId: "request-1",
			targetCredentialId: null,
		});
	});
});

describe("whether an agent's backend keeps a change for its rest", () => {
	const profile = (missingCapabilities: string[], protocolSupported = true) =>
		[{ id: "local", protocolSupported, missingCapabilities }] as never;

	it("is what this computer pinned that backend to declare", async () => {
		expect(await backendWaitsForRest("local", async () => profile([]))).toBe(true);
		expect(
			await backendWaitsForRest("local", async () => profile([AT_REST_CAPABILITY])),
		).toBe(false);
		expect(
			await backendWaitsForRest("local", async () => profile([], false)),
		).toBe(false);
	});

	it("is no for a backend that can't be told", async () => {
		expect(await backendWaitsForRest(undefined, async () => profile([]))).toBe(false);
		expect(await backendWaitsForRest("ssh-dev", async () => profile([]))).toBe(false);
		expect(
			await backendWaitsForRest("local", async () => {
				throw new Error("backend_transport_unavailable");
			}),
		).toBe(false);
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

	it("asks for the wish to go on with its press only: the backend keeps one that waits (#4621)", () => {
		const settings = (base: object) => ({ ...base, model: "neon" }) as never;
		expect(waitingChangeRequest(undefined, { settings, goesOn: true }).goesOn).toBe(true);
		const waits = agentWaitingChange({
			atRest: {
				changeId: "change-1",
				askedRevision: 1,
				choice: { model: { id: "neon" } },
				askedAtMs: 1,
				deadlineMs: 2,
				goesOnFrom: "epoch-1:stop-1",
			},
		});
		for (const edit of [{ account: { id: "work" } }, { settings }, { settings: "drop" as const }]) {
			expect(waitingChangeRequest(waits, edit).goesOn).toBeUndefined();
		}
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
		// Nothing of it waits any more.
		expect(waitingChangeAsks(waitingChangeRequest(ended))).toBe(false);
	});

	it("asks again for a change that ended when its person applies it now", () => {
		const ended = agentWaitingChange({
			atRest: kept(
				{ account: { id: "work" }, interactionProfile: "structured_protocol" },
				"deadline_passed",
			),
		});
		expect(waitingChangeRequest(ended, {}, true)).toEqual({
			targetInteractionProfile: "structured_protocol",
			account: { id: "work" },
			replaces: "change-1",
		});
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
