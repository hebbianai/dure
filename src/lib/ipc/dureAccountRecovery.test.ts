import { expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { createAccountRecoveryClient } from "./dureAccountRecovery";

const profile = {
	schemaVersion: 1,
	providerId: "codex",
	referenceId: "shared",
	credentialGeneration: "generation-a",
};
const authority = testDureBackendRouteAuthority("team", "process-1", "team");
function envelope(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: "team",
		backendGeneration: "process-1",
		routeAuthority: authority,
		result: { schemaVersion: 1, ...result },
	};
}
it("reads the server pool and writes only against the observed route and revision", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope({ policy: null, profiles: [profile] }))
		.mockResolvedValueOnce(
			envelope({
				policy: {
					schemaVersion: 1,
					providerId: "codex",
					revision: 1,
					enabled: true,
					accounts: [{ profile, name: "Team" }],
					activatedAtMs: 100,
					updatedAtMs: 100,
				},
			}),
		);
	const client = createAccountRecoveryClient("team", invoke);
	const snapshot = await client.get("codex");
	const policy = await client.put(
		{
			providerId: "codex",
			enabled: true,
			expectedRevision: 0,
			idempotencyKey: "request-a",
			accounts: [{ profile: snapshot.profiles[0]!, name: "Team" }],
		},
		snapshot.routeAuthority,
	);
	expect(policy.revision).toBe(1);
	expect(invoke.mock.calls[1]?.[1]).toMatchObject({
		operation: "provider_recovery.put",
		route: { kind: "exact", authority },
		body: { expectedRevision: 0, idempotencyKey: "request-a" },
	});
});
it("rejects a different provider snapshot rather than offering its profiles", async () => {
	const invoke = vi.fn().mockResolvedValue(
		envelope({
			policy: null,
			profiles: [{ ...profile, providerId: "claude" }],
		}),
	);
	await expect(
		createAccountRecoveryClient("team", invoke).get("codex"),
	).rejects.toMatchObject({ code: "provider_recovery_response_invalid" });
});

it("reads the logins an Agent ran on, and nothing either way from an older backend", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({ policy: null, profiles: [profile], agentRan: [profile] }),
		)
		.mockResolvedValueOnce(envelope({ policy: null, profiles: [profile] }))
		.mockResolvedValueOnce(
			envelope({
				policy: null,
				profiles: [profile],
				agentRan: [{ ...profile, providerId: "claude" }],
			}),
		);
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.get("codex")).resolves.toMatchObject({
		agentRan: [profile],
	});
	await expect(client.get("codex")).resolves.toMatchObject({ agentRan: null });
	await expect(client.get("codex")).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

it("reads which accounts keep conversations of their own still", async () => {
	const own = { ...profile, keptFolder: "~/kept" };
	const answers = [
		{ ownConversations: [own, { ...own, staysBehind: 3 }] },
		{},
		{ ownConversations: [{ ...own, providerId: "claude" }] },
		{ ownConversations: [{ ...own, staysBehind: -1 }] },
		{ ownConversations: [{ ...own, keptFolder: "" }] },
		{ ownConversations: [{ ...own, files: ["notes.md"] }] },
	];
	const invoke = vi.fn();
	for (const answer of answers) {
		invoke.mockResolvedValueOnce(
			envelope({ policy: null, profiles: [profile], ...answer }),
		);
	}
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.get("codex")).resolves.toMatchObject({
		ownConversations: [
			{ profile, keptFolder: "~/kept", staysBehind: 0 },
			{ profile, keptFolder: "~/kept", staysBehind: 3 },
		],
	});
	// A backend that predates sharing says nothing, which is not "none".
	await expect(client.get("codex")).resolves.toMatchObject({
		ownConversations: null,
	});
	for (const _ of answers.slice(2)) {
		await expect(client.get("codex")).rejects.toMatchObject({
			code: "provider_recovery_response_invalid",
		});
	}
});

it("reads blockedProfiles for occupied account folders, and null from an older backend (#3530)", async () => {
	const blocked = {
		...profile,
		check: "credential_overlay_wrong_type",
		entries: ["sessions"],
	};
	const answers = [
		{ blockedProfiles: [blocked, { ...blocked, check: "credential_overlay_wrong_target", more: 2 }] },
		{},
		{ blockedProfiles: [{ ...blocked, providerId: "claude" }] },
		{ blockedProfiles: [{ ...blocked, check: "credential_overlay_io" }] },
		{ blockedProfiles: [{ ...blocked, entries: [] }] },
		{ blockedProfiles: [{ ...blocked, entries: ["../skills"] }] },
		{ blockedProfiles: [{ ...blocked, entries: ["a b"] }] },
		{ blockedProfiles: [{ ...blocked, more: -1 }] },
	];
	const invoke = vi.fn();
	for (const answer of answers) {
		invoke.mockResolvedValueOnce(
			envelope({ policy: null, profiles: [profile], ...answer }),
		);
	}
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.get("codex")).resolves.toMatchObject({
		blockedProfiles: [
			{ profile, check: "credential_overlay_wrong_type", entries: ["sessions"], more: 0 },
			{ profile, check: "credential_overlay_wrong_target", entries: ["sessions"], more: 2 },
		],
	});
	// Older backends omit blockedProfiles; treated as unknown, never blocking.
	await expect(client.get("codex")).resolves.toMatchObject({
		blockedProfiles: null,
	});
	for (const _ of answers.slice(2)) {
		await expect(client.get("codex")).rejects.toMatchObject({
			code: "provider_recovery_response_invalid",
		});
	}
});

it("reads the names a backend keeps for its logins, and none from an older backend (#2659)", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				policy: null,
				profiles: [profile],
				names: [{ credentialGeneration: "generation-a", name: "Office" }],
			}),
		)
		.mockResolvedValueOnce(envelope({ policy: null, profiles: [profile] }))
		.mockResolvedValueOnce(
			envelope({
				policy: null,
				profiles: [profile],
				names: [{ credentialGeneration: "generation-a" }],
			}),
		);
	const client = createAccountRecoveryClient("team", invoke);
	expect((await client.get("codex")).names).toEqual(
		new Map([["generation-a", "Office"]]),
	);
	expect((await client.get("codex")).names).toBeNull();
	await expect(client.get("codex")).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

it("reads account choices against the conversation's exact server route", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValue(envelope({ policy: null, profiles: [profile] }));
	await createAccountRecoveryClient("team", invoke).get("codex", authority);
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "provider_recovery.get",
		route: { kind: "exact", authority },
	});
});

it("asks a backend to observe every login only when told, and reads what it observed", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope({ policy: null, profiles: [profile] }))
		.mockResolvedValueOnce(
			envelope({
				policy: null,
				profiles: [profile],
				logins: [
					{ credentialGeneration: "generation-a", signedIn: true, usage: null },
				],
			}),
		);
	const client = createAccountRecoveryClient("team", invoke);

	await expect(client.get("codex", authority)).resolves.toMatchObject({
		logins: null,
	});
	const observed = await client.get("codex", authority, {
		observeLogins: true,
	});

	expect(invoke.mock.calls.map(([, request]) => request.body)).toEqual([
		{ schemaVersion: 1, providerId: "codex" },
		{ schemaVersion: 1, providerId: "codex", observeLogins: true },
	]);
	expect(observed.logins).toEqual(
		new Map([["generation-a", { signedIn: true, usage: null }]]),
	);
});

it("reads without observing logins from a backend that predates it", async () => {
	const invoke = vi
		.fn()
		.mockRejectedValueOnce({
			code: "backend_transport_profile_capability_missing",
			message: "missing",
			details: { capability: "account_recovery.login_observation.v1" },
		})
		.mockResolvedValueOnce(envelope({ policy: null, profiles: [profile] }));

	await expect(
		createAccountRecoveryClient("team", invoke).get("codex", authority, {
			observeLogins: true,
		}),
	).resolves.toMatchObject({ profiles: [profile], logins: null });
	expect(invoke.mock.calls[1]?.[1]).toMatchObject({
		body: { schemaVersion: 1, providerId: "codex" },
	});
	expect(invoke.mock.calls[1]?.[1].body).not.toHaveProperty("observeLogins");
});

it("asks which provider a wait ends at, and lists the waits of a backend that can't say", async () => {
	const wait = { agentId: "agent-1", attemptId: "recovery-1", resumeAtMs: 1_800_000_000_000 };
	const on = { agentId: "agent-1", attemptId: "recovery-1", providerId: "codex" };
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope({ waits: [wait], resumeOn: [on, { ...on, providerId: 1 }] }))
		.mockRejectedValueOnce({
			code: "backend_transport_profile_capability_missing",
			message: "missing",
			details: { capability: "account_recovery.waits.resume_on.v1" },
		})
		.mockResolvedValueOnce(envelope({ waits: [wait] }));
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toMatchObject({ waits: [wait], resumeOn: [on] });
	expect(invoke.mock.calls[0]?.[1].body).toEqual({ schemaVersion: 1, resumeOn: true });
	await expect(client.waits()).resolves.not.toHaveProperty("resumeOn");
	expect(invoke.mock.calls[2]?.[1].body).toEqual({ schemaVersion: 1 });
});

it("lists the backend's recovery waits and rejects a malformed one", async () => {
	const wait = {
		agentId: "agent-1",
		attemptId: "recovery-1",
		resumeAtMs: 1_800_000_000_000,
	};
	const move = {
		agentId: "agent-2",
		terminalEpoch: "terminal-epoch-1",
		stoppedAttentionId: "attention-3",
	};
	const moving = {
		agentId: "agent-3",
		terminalEpoch: "terminal-epoch-1",
		movingAttentionId: "attention-4",
	};
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				waits: [wait],
				signedOutSwitches: [move, moving],
				// Why each waiting agent stays; an entry it cannot read costs
				// only itself.
				held: [
					{ agentId: "agent-1", held: "other_organization" },
					{ agentId: "agent-2", held: "moved" },
				],
			}),
		)
		// A backend that predates the sign-out list moves no sign-out.
		.mockResolvedValueOnce(envelope({ waits: [wait] }))
		.mockResolvedValueOnce(
			envelope({ waits: [{ ...wait, resumeAtMs: "soon" }] }),
		)
		.mockResolvedValueOnce(envelope({ waits: [], signedOutSwitches: {} }));
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toEqual({
		waits: [wait],
		signedOutSwitches: [move, moving],
		held: [{ agentId: "agent-1", held: "other_organization" }],
	});
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "agent_recovery.waits",
		route: { kind: "selected" },
		body: { schemaVersion: 1 },
	});
	await expect(client.waits()).resolves.toEqual({
		waits: [wait],
		signedOutSwitches: [],
		held: [],
	});
	for (let malformed = 0; malformed < 2; malformed += 1) {
		await expect(client.waits()).rejects.toMatchObject({
			code: "provider_recovery_response_invalid",
		});
	}
});

/** #976 review: one sign-out entry this client cannot read, or one a newer
 * backend extended, costs only itself; the waits and the other moves stay. */
it("keeps the rest of the waits read past one sign-out entry it cannot read", async () => {
	const wait = {
		agentId: "agent-1",
		attemptId: "recovery-1",
		resumeAtMs: 1_800_000_000_000,
	};
	const move = { agentId: "agent-2", terminalEpoch: "terminal-epoch-1" };
	const invoke = vi.fn().mockResolvedValue(
		envelope({
			waits: [wait],
			signedOutSwitches: [
				{ ...move, terminalEpoch: "" },
				{ agentId: "agent-3", terminalEpoch: "t", stoppedAttentionId: 7 },
				{ ...move, attemptStartedAtMs: 1 },
			],
		}),
	);
	await expect(
		createAccountRecoveryClient("team", invoke).waits(),
	).resolves.toEqual({
		waits: [wait],
		signedOutSwitches: [move],
		held: [],
	});
});

/** #1329: the pins every Agent on a backend has, so the phone's switch shows
 * one without asking for each Agent. */
it("lists the pinned Agents, and says nothing of pins where a backend predates the list", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({ waits: [], signedOutSwitches: [], pinned: ["agent-1", 7, ""] }),
		)
		.mockResolvedValueOnce(envelope({ waits: [], signedOutSwitches: [] }))
		.mockResolvedValueOnce(
			envelope({ waits: [], signedOutSwitches: [], pinned: "agent-1" }),
		);
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toEqual({
		waits: [],
		signedOutSwitches: [],
		held: [],
		pinned: ["agent-1"],
	});
	await expect(client.waits()).resolves.not.toHaveProperty("pinned");
	await expect(client.waits()).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

/** #1490: every Agent recovery keeps on its account, pinned or on an account
 * not on the recovery list; a backend that predates the list omits it. */
it("lists the Agents recovery keeps on their account", async () => {
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				waits: [],
				signedOutSwitches: [],
				pinned: ["agent-1"],
				kept: ["agent-1", "agent-2"],
			}),
		)
		.mockResolvedValueOnce(
			envelope({ waits: [], signedOutSwitches: [], pinned: [], kept: "agent-2" }),
		);
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toEqual({
		waits: [],
		signedOutSwitches: [],
		held: [],
		pinned: ["agent-1"],
		kept: ["agent-1", "agent-2"],
	});
	await expect(client.waits()).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

/** #1925: every terminal Agent a quota group's limit stopped that nothing
 * continues, beside the waits. An entry it cannot read, or one a newer
 * backend extended, costs only itself; a backend that predates the list
 * omits it. */
it("lists the limits reached that nothing continues, entry by entry", async () => {
	const limit = {
		agentId: "agent-1",
		terminalEpoch: "terminal-epoch-1",
		attentionId: "attention-3",
		resetsAtMs: 1_800_000_000_000,
	};
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				waits: [],
				signedOutSwitches: [],
				limitsReached: [
					limit,
					{ ...limit, agentId: "agent-2", resetsAtMs: "soon" },
					{ ...limit, agentId: "agent-3", attentionId: "" },
					{ ...limit, agentId: "agent-4", kind: "limit_reached", group: "Gemini" },
				],
			}),
		)
		.mockResolvedValueOnce(envelope({ waits: [], signedOutSwitches: [] }))
		.mockResolvedValueOnce(
			envelope({ waits: [], signedOutSwitches: [], limitsReached: {} }),
		);
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toEqual({
		waits: [],
		signedOutSwitches: [],
		held: [],
		limitsReached: [limit, { ...limit, agentId: "agent-4" }],
	});
	await expect(client.waits()).resolves.not.toHaveProperty("limitsReached");
	await expect(client.waits()).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

it("reads why recovery holds an agent and every move it made", async () => {
	const side = (name: string, organization: unknown) => ({ name, organization });
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				recovery: null,
				held: "other_organization",
				moves: [
					{
						attemptId: "recovery-1",
						failureItemId: "failure-1",
						from: side("Personal", { id: "org-a", name: "Example Co", plan: "team" }),
						to: side("Work", null),
					},
					// A terminal agent's move answers no Chat item.
					{
						attemptId: "recovery-2",
						from: side("Work", null),
						to: side("Personal", { id: "org-a", kind: "company" }),
					},
					// One it cannot read costs only itself.
					{ attemptId: "recovery-3", from: side("", null), to: side("x", null) },
				],
			}),
		)
		// A backend that predates both says nothing either way.
		.mockResolvedValueOnce(envelope({ recovery: null }))
		.mockResolvedValueOnce(envelope({ recovery: null, held: "maybe" }))
		.mockResolvedValueOnce(
			envelope({
				recovery: null,
				held: "outside_group",
				heldDetail: {
					account: "Account A",
					refused: [
						{
							account: "Account C",
							reason: "Account C isn't in a group with Account A.",
						},
					],
					groupAccounts: [
						{ accountId: "acc-b", account: "Account B", needs: "not_listed" },
					],
				},
				moves: [],
			}),
		);
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.read("agent-1")).resolves.toEqual({
		held: "other_organization",
		moves: [
			{
				attemptId: "recovery-1",
				failureItemId: "failure-1",
				from: side("Personal", { id: "org-a", name: "Example Co", plan: "team" }),
				to: side("Work", null),
			},
			{
				attemptId: "recovery-2",
				from: side("Work", null),
				to: side("Personal", { id: "org-a" }),
			},
		],
	});
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "agent_recovery.read",
		body: { schemaVersion: 1, agentId: "agent-1" },
	});
	await expect(client.read("agent-1")).resolves.toEqual({ held: null, moves: [] });
	// A reason a newer backend adds reads as a plain wait and keeps the moves.
	await expect(client.read("agent-1")).resolves.toEqual({ held: null, moves: [] });
	await expect(client.read("agent-1")).resolves.toEqual({
		held: "outside_group",
		heldDetail: {
			account: "Account A",
			refused: [
				{
					account: "Account C",
					reason: "Account C isn't in a group with Account A.",
				},
			],
			groupAccounts: [
				{ accountId: "acc-b", account: "Account B", needs: "not_listed" },
			],
		},
		moves: [],
	});
});

it("reads the account a move at the limit takes first, or that the backend names none", async () => {
	const profile = { schemaVersion: 1, providerId: "codex", referenceId: "home", credentialGeneration: "generation-1" };
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope({ suggestion: profile }))
		.mockResolvedValueOnce(envelope({ suggestion: null }))
		.mockResolvedValueOnce(envelope({}));
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.suggestion("agent-1")).resolves.toMatchObject({ referenceId: "home" });
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "agent_recovery.read",
		body: { schemaVersion: 1, agentId: "agent-1", suggest: true },
	});
	await expect(client.suggestion("agent-1")).resolves.toBeNull();
	await expect(client.suggestion("agent-1")).rejects.toMatchObject({ code: "provider_recovery_response_invalid" });
});

it("reads an agent on an account not on the recovery list as kept there", async () => {
	const unpinned = { agentId: "agent-1", pinned: false, pinnedAtMs: null };
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope({ ...unpinned, kept: "unlisted" }))
		.mockResolvedValueOnce(envelope({ ...unpinned, kept: "" }));
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.pin("agent-1")).resolves.toMatchObject({
		pin: { ...unpinned, kept: true },
	});
	await expect(client.pin("agent-1")).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

it("keeps an agent on its account only against the backend that served its pin", async () => {
	const pin = (pinned: boolean) => ({
		agentId: "agent-1",
		pinned,
		pinnedAtMs: pinned ? 7 : null,
	});
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(envelope(pin(false)))
		.mockResolvedValueOnce(envelope(pin(true)))
		// A pin for another agent, or one the backend did not record.
		.mockResolvedValueOnce(envelope({ ...pin(true), agentId: "agent-2" }))
		.mockResolvedValueOnce(envelope(pin(false)));
	const client = createAccountRecoveryClient("team", invoke);
	const read = await client.pin("agent-1");
	// A backend that predates `kept` keeps only a pinned agent.
	expect(read).toEqual({
		pin: { ...pin(false), kept: false },
		routeAuthority: authority,
	});
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "agent_recovery.pin.get",
		body: { schemaVersion: 1, agentId: "agent-1" },
	});
	await expect(
		client.setPin("agent-1", true, read.routeAuthority),
	).resolves.toEqual({ ...pin(true), kept: true });
	expect(invoke.mock.calls[1]?.[1]).toMatchObject({
		operation: "agent_recovery.pin.put",
		route: { kind: "exact", authority },
		body: { schemaVersion: 1, agentId: "agent-1", pinned: true },
	});
	await expect(client.pin("agent-1")).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
	await expect(
		client.setPin("agent-1", true, read.routeAuthority),
	).rejects.toMatchObject({ code: "provider_recovery_response_invalid" });
});

it("asks only a backend that offered limit notices, on that exact route", async () => {
	const invoke = vi.fn()
		.mockResolvedValueOnce(envelope({ waits: [] }))
		.mockResolvedValueOnce(envelope({ waits: [], limitNotices: true }))
		.mockResolvedValueOnce(envelope({ limit: true }));
	const client = createAccountRecoveryClient("team", invoke);
	expect(await client.ownsLimit("a", "episode")).toBe(false);
	expect(invoke).toHaveBeenCalledTimes(1);
	expect(await client.ownsLimit("a", "episode")).toBe(true);
	expect(invoke.mock.calls[2]?.[1]).toMatchObject({
		operation: "agent_recovery.waits",
		route: { kind: "exact", authority },
		body: { schemaVersion: 1, limitEpisode: { agentId: "a", eventId: "episode" } },
	});
});

it("moves only an offered group on the exact generation that served it", async () => {
	const id = "a".repeat(32);
	const limit = { count: 2, window: "weekly", account: "Work", resetsAtMs: Date.now() + 60000 };
	const offer = { id, limit, target: "Home" };
	const invoke = vi.fn()
		.mockResolvedValueOnce(envelope({ waits: [], limitMoves: [
			{ ...offer, id: "agent-1" }, { ...offer, target: " " },
			{ ...offer, limit: { ...limit, count: 1 } },
			{ ...offer, limit: { ...limit, resetsAtMs: 1 } }, offer,
		] }))
		.mockResolvedValueOnce(envelope({ moved: 1, skipped: 1, reason: "busy" }))
		.mockResolvedValueOnce(envelope({ moved: 3, skipped: 0, reason: null }));
	const client = createAccountRecoveryClient("team", invoke);
	const { limitMoves } = await client.waits();
	expect(limitMoves).toEqual([{ ...offer, authority, profileId: "team" }]);
	await expect(client.move(limitMoves![0]!)).resolves.toEqual({ moved: 1, skipped: 1, reason: "busy" });
	expect(invoke.mock.calls[1]?.[1]).toMatchObject({
		operation: "agent_runtime.transition", route: { kind: "exact", authority },
		body: { schemaVersion: 1, limitMove: id },
	});
	await expect(client.move(limitMoves![0]!)).rejects.toMatchObject({ code: "provider_recovery_response_invalid" });
});

/** #4588: the Chat Agents a usage limit stopped, with the failure of each, and
 * #4621: the stop each waiting terminal Agent waits after.
 * An odd value reads as absent and never costs the lists beside it. */
it.each(["chatLimitsReached", "waitedLimits"])("lists limits apart from `limitsReached`: %s", async (list) => {
	const limit = {
		agentId: "chat-1",
		terminalEpoch: "interaction-1:timeline-1",
		attentionId: "failed-1",
		resetsAtMs: 1_800_000_000_000,
	};
	const answers = async (value: unknown) => {
		const invoke = vi
			.fn()
			.mockResolvedValueOnce(envelope({ waits: [], signedOutSwitches: [], [list]: value }));
		return createAccountRecoveryClient("team", invoke).waits();
	};
	const none = { waits: [], signedOutSwitches: [], held: [] };
	await expect(
		answers([limit, ...["soon", 0, -1, 1.5, null].map((resetsAtMs) => ({ ...limit, resetsAtMs }))]),
	).resolves.toEqual({ ...none, [list]: [limit] });
	for (const odd of [undefined, null, {}, "soon", []])
		await expect(answers(odd)).resolves.toEqual(none);
});

/** #4529: beside the waits, and what the person chose for one of them. */
it("lists the waits after a passing fault, and settles one", async () => {
	const fault = { agentId: "agent-1", attemptId: "attempt-1" };
	const over = { agentId: "agent-4", terminalEpoch: "terminal-epoch-4", attentionId: "attention-4", outcome: "lasts" };
	const invoke = vi
		.fn()
		.mockResolvedValueOnce(
			envelope({
				waits: [],
				signedOutSwitches: [],
				faults: [
					{ ...fault, cause: "connection_lost", unreached: false },
					{ ...fault, agentId: "agent-2", cause: null, unreached: true },
					// A cause this build doesn't know, and an entry it can't read.
					{ ...fault, agentId: "agent-3", cause: "maintenance" },
					{ agentId: "agent-5" },
				],
				// One entry whose outcome this build doesn't know, and one it can't read.
				faultsOver: [over, { ...over, agentId: "agent-6", outcome: "left" }, { ...over, outcome: "paused" }, { agentId: "agent-7" }],
				faultProviders: ["claude"],
			}),
		)
		.mockResolvedValueOnce(envelope({ settled: true }))
		.mockResolvedValueOnce(envelope({}));
	const client = createAccountRecoveryClient("team", invoke);
	await expect(client.waits()).resolves.toMatchObject({
		faults: [
			{ ...fault, cause: "connection_lost" },
			{ ...fault, agentId: "agent-2", unreached: true },
			{ ...fault, agentId: "agent-3" },
		],
		faultsOver: [over, { ...over, agentId: "agent-6", outcome: "left" }],
		faultProviders: ["claude"],
	});
	await expect(client.settleFault(fault, false)).resolves.toBe(true);
	expect(JSON.stringify(invoke.mock.calls[1])).toContain('"goOn":false');
	await expect(client.settleFault(fault, true)).rejects.toMatchObject({
		code: "provider_recovery_response_invalid",
	});
});

it.each([true, false, undefined, "true"])("reads only boolean first setup observations (%s)", async (open) => {
	const invoke = vi.fn().mockResolvedValue(envelope({
		policy: null,
		profiles: [{ ...profile, providerId: "antigravity" }],
		defaultFirstSetupOpen: open,
		logins: [{ credentialGeneration: profile.credentialGeneration, firstSetupOpen: open }],
	}));
	const result = await createAccountRecoveryClient("team", invoke).get("antigravity", undefined, { observeLogins: true });
	const expected = typeof open === "boolean" ? open : undefined;
	expect(result.logins?.get(profile.credentialGeneration)?.firstSetupOpen).toBe(expected);
	expect(result.defaultFirstSetupOpen).toBe(expected);
});
