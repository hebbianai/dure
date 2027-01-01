import { describe, expect, it, vi } from "vitest";
import {
	AccountSwitchFailure,
	sharingNotAgreed,
} from "@/lib/agents/accountSwitchFailure";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { AccountProfile, Agent, Project } from "@/types";
import {
	createHubSessionAccountAnswerer,
	type SessionAccountPorts,
} from "./sessionAccountBridge";
import type {
	HubSessionAccountDispatch,
	HubSessionAccountReply,
} from "./sessionAccountWire";

const accounts: AccountProfile[] = [
	{ id: "acct-work", provider: "claude", name: "Work", dir: "/profiles/work" },
	{
		id: "acct-spare",
		provider: "claude",
		name: "Spare",
		dir: "/profiles/spare",
	},
];

const projects = [
	{ id: "project-1", path: "/work/app", kind: "local" },
	{ id: "project-remote", path: "/srv/app", kind: "ssh", sshHostId: "host-1" },
] as Project[];

function agent(credentialId = "acct-work"): Agent {
	return {
		id: "agent-1",
		provider: "claude",
		projectId: "project-1",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: "hmux-1",
			workspaceId: "ws-1",
			credentialId,
		},
	} as Agent;
}

/** A session on another computer: through its Dure backend, or straight
 * over SSH when `backendProfileId` is undefined. */
function remoteAgent(backendProfileId: string | undefined): Agent {
	return {
		id: "agent-remote",
		provider: "claude",
		projectId: "project-remote",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "host-1",
			sessionId: "hmux-1",
			workspaceId: "ws-1",
			createIdempotencyKey: "create-1",
			credentialId: "acct-work",
			...(backendProfileId ? { backendProfileId } : {}),
		},
	} as Agent;
}

const ranOn = (referenceId: string) => ({
	schemaVersion: 1 as const,
	providerId: "claude",
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});

/** A backend's registry that lists `profiles` and says which ran an Agent. */
const registryOf = (
	agentRan: ReturnType<typeof ranOn>[] | null,
	profiles: ReturnType<typeof ranOn>[] = [],
) => ({ profiles, policy: null, agentRan, logins: null });

function harness(overrides: Partial<SessionAccountPorts> = {}) {
	const replies: HubSessionAccountReply[] = [];
	let current = agent();
	const ports: SessionAccountPorts = {
		agentForSession: (sessionId) =>
			sessionId === "hmux-1" ? current : undefined,
		agentById: ({ agentId }) => (agentId === current.id ? current : undefined),
		sessionIdOf: (agent) => agent.runtimeBinding?.sessionId,
		accounts: () => accounts,
		projects: () => projects,
		usage: async () => {
			throw new Error("usage is advisory");
		},
		registry: async () => {
			throw new Error("whether an Agent ran is advisory");
		},
		switchAccount: async (_agentId, target) => {
			current = agent(target ?? undefined);
			return { kind: "completed", conversationId: "conv-1" };
		},
		keepAccount: async () => false,
		switching: () => false,
		report: async (_requestId, reply) => {
			replies.push(reply);
			return true;
		},
		now: () => 1_000_000,
		...overrides,
	};
	return { answer: createHubSessionAccountAnswerer(ports), replies };
}

/** A hub deadline the switches in these tests never come near. */
const HUB_DEADLINE_MS = 16_000;

const read: HubSessionAccountDispatch = {
	request_id: "session-account-1",
	answer_within_ms: HUB_DEADLINE_MS,
	session_id: "hmux-1",
};

function press(
	account_id: string | null,
	action_id = "press-1",
	answer_within_ms = HUB_DEADLINE_MS,
): HubSessionAccountDispatch {
	return {
		request_id: "session-account-2",
		answer_within_ms,
		session_id: "hmux-1",
		switch: { action_id, account_id },
	};
}

describe("createHubSessionAccountAnswerer", () => {
	it.each([true, false])("keeps the session's backend for Cancel, switch and retry (remote first: %s)", async (first) => {
		const other = agent();
		const remote = remoteAgent("server");
		const onServer = (sessionId: string, credentialId: string) => ({
			...remote, id: other.id,
			runtimeBinding: { ...remote.runtimeBinding!, sessionId, credentialId },
		}) as Agent;
		let current: Agent = {
			...onServer("server-1", "acct-work"),
			atRest: { changeId: "change", choice: { account: { id: "acct-spare" } } } as Agent["atRest"],
		};
		const agents = () => first ? [current, other] : [other, current];
		const owner = { agentId: other.id, backendProfileId: "server" };
		const keepAccount = vi.fn(async () => { current = { ...current, atRest: undefined }; });
		const switchAccount = vi.fn(async () => {
			current = onServer("server-2", "acct-spare");
			return { kind: "completed" as const, conversationId: null };
		});
		const registry = vi.fn(async (_profile: string) => registryOf(null, accounts.map(({ id }) => ranOn(id))));
		const { answer, replies } = harness({
			agentForSession: (id) => agents().find((one) => one.runtimeBinding?.sessionId === id),
			agentById: ({ agentId, backendProfileId }) => {
				const found = resolveBackendAgentTarget(agents(), projects, agentId, backendProfileId);
				return found.kind === "match" ? found.agent : undefined;
			},
			keepAccount, switchAccount, registry,
		});
		const send = (account: string, action: string) => answer({ ...press(account, action), session_id: "server-1" });
		await send("acct-work", "keep");
		await send("acct-spare", "change");
		await send("acct-spare", "change");
		await send("acct-work", "late-cancel");
		expect(replies[3]).toMatchObject({ outcome: "refused", code: "session_missing", accounts: [] });
		expect(replies[3]).not.toHaveProperty("sessionId");
		expect(keepAccount).toHaveBeenCalledExactlyOnceWith(owner);
		expect(switchAccount).toHaveBeenCalledExactlyOnceWith(owner, "acct-spare");
		expect(replies[0]).toMatchObject({ outcome: "switched", sessionId: "server-1" });
		for (const reply of replies.slice(1, 3)) {
			expect(reply).toMatchObject({ outcome: "switched", sessionId: "server-2" });
			expect(reply.accounts.find((one) => one.current)?.accountId).toBe("acct-spare");
		}
		expect(registry.mock.calls.every(([profile]) => profile === "server")).toBe(true);
	});

	it("names the session from the same record even if the store changes during the list read", async () => {
		let current = agent("acct-spare");
		const agentById = vi.fn(() => current);
		const { answer, replies } = harness({
			agentById,
			usage: async () => {
				current = { ...agent(), runtimeBinding: { ...agent().runtimeBinding!, sessionId: "later" } };
				throw new Error("offline");
			},
		});
		await answer(press("acct-spare"));
		expect(agentById).toHaveBeenCalledOnce();
		expect(replies[0].sessionId).toBe("hmux-1");
		expect(replies[0].accounts.find((one) => one.current)?.accountId).toBe("acct-spare");
	});

	it("keeps a direct SSH switch without a backend", async () => {
		const direct = remoteAgent(undefined);
		const switchAccount = vi.fn(async () => ({ kind: "completed" as const, conversationId: null }));
		const { answer } = harness({ agentForSession: () => direct, agentById: () => direct, switchAccount });
		await answer(press("acct-spare"));
		expect(switchAccount).toHaveBeenCalledExactlyOnceWith({ agentId: direct.id, backendProfileId: undefined }, "acct-spare");
	});

	it("lists the selector's accounts without usage when usage cannot be read", async () => {
		const { answer, replies } = harness();
		await answer(read);
		expect(replies).toEqual([
			{
				outcome: "listed",
				sessionId: "hmux-1",
				accounts: [
					{ accountId: null, current: false, pending: false },
					{
						accountId: "acct-work",
						label: "Work",
						current: true,
						pending: false,
					},
					{
						accountId: "acct-spare",
						label: "Spare",
						current: false,
						pending: false,
					},
				],
			},
		]);
	});

	it("reads the usage of the session's provider", async () => {
		const asked: string[] = [];
		const { answer } = harness({
			usage: async (provider) => {
				asked.push(provider);
				throw new Error("usage is advisory");
			},
		});
		await answer(read);
		expect(asked).toEqual(["claude"]);
	});

	it("marks the accounts the session's backend ran an Agent on, never the default", async () => {
		const registry = vi.fn(async () => registryOf([ranOn("acct-work")]));
		const { answer, replies } = harness({ registry });
		await answer(read);
		expect(registry).toHaveBeenCalledWith("local", "claude", true);
		const [fallback, work, spare] = replies[0].accounts;
		expect(fallback).not.toHaveProperty("agentRan");
		expect(work).toMatchObject({ accountId: "acct-work", agentRan: true });
		expect(spare).toMatchObject({ accountId: "acct-spare", agentRan: false });
	});

	it("carries signed-out timestamp and last observed fact for local logins", async () => {
		const expiresAtMs = 1_800_000_000_000;
		const registry = vi.fn(async () => ({
			profiles: [ranOn("acct-work"), ranOn("acct-spare")],
			policy: null,
			agentRan: [ranOn("acct-work")],
			logins: new Map([
				[
					"generation-acct-work",
					{
						signedIn: true,
						loginExpiresAtMs: expiresAtMs,
						usage: null,
					},
				],
				[
					"generation-acct-spare",
					{
						signedIn: false,
						signedOut: {
							sinceMs: 1_700_000_000_000,
							lastSeen: "login_refused" as const,
						},
						loginExpiresAtMs: expiresAtMs,
						usage: null,
					},
				],
			]),
		}));
		const { answer, replies } = harness({ registry });
		await answer(read);
		const work = replies[0].accounts.find(
			(choice) => choice.accountId === "acct-work",
		);
		const spare = replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		);
		expect(work?.loginExpiresAtMs).toBe(expiresAtMs);
		expect(spare?.signedOut).toEqual({
			sinceMs: 1_700_000_000_000,
			lastSeen: "login_refused",
		});
		expect(spare?.loginExpiresAtMs).toBeUndefined();
	});

	/** A switch registers the account on the backend that hosts the session,
	 * so that backend, not this computer's, knows whether an Agent ran there. */
	it("asks the backend that hosts a session on another computer, and offers its logins", async () => {
		const registry = vi.fn(async () =>
			registryOf([], [ranOn("claude-work"), ranOn("acct-work")]),
		);
		const remote = remoteAgent("remote-box");
		const { answer, replies } = harness({
			registry,
			agentForSession: () => remote,
		});
		await answer(read);
		expect(registry).toHaveBeenCalledWith("remote-box", "claude", true);
		// This computer's accounts never reach a remote backend's host.
		expect(replies[0].accounts).toEqual([
			{ accountId: null, current: false, pending: false },
			{
				accountId: "claude-work",
				label: "work",
				current: false,
				pending: false,
				agentRan: false,
			},
			{
				// Nothing names this login: the phone gets no bare ID as a name.
				accountId: "acct-work",
				label: `${t("agents.account.unnamedLogin")} · acct-work`,
				unnamed: true,
				current: true,
				pending: false,
				agentRan: false,
			},
		]);
	});

	it("says a remote backend's logins could not be read rather than guessing the session's", async () => {
		const remote = remoteAgent("remote-box");
		const { answer, replies } = harness({
			registry: async () => {
				throw new Error("unreachable");
			},
			agentForSession: () => remote,
			agentById: () => remote,
		});
		await answer(read);
		await answer(press(null));
		for (const reply of replies) {
			expect(reply).toMatchObject({
				outcome: "refused",
				code: "failed",
				detail: t("agents.account.hostLoginsFailed", { host: "remote-box" }),
			});
		}
	});

	it("never reads this computer's usage for a chat session on a remote backend", async () => {
		const usage = vi.fn(async () => {
			throw new Error("not this computer's");
		});
		const chat = {
			id: "agent-chat",
			provider: "claude",
			projectId: "project-remote",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "remote-box",
				interactionSessionId: "interaction-1",
			},
		} as unknown as Agent;
		const { answer, replies } = harness({
			usage,
			registry: async () => registryOf(null, [ranOn("claude-work")]),
			agentForSession: () => chat,
		});
		await answer(read);
		expect(replies[0].outcome).toBe("listed");
		expect(usage).not.toHaveBeenCalled();
	});

	it("uses only the SSH backend's logins and usage for a folderless Chat", async () => {
		const usage = vi.fn(async () => {
			throw new Error("not this computer's");
		});
		const registry = vi.fn(async () => registryOf(null, [ranOn("claude-work")]));
		const chat: Agent = {
			...agent(),
			projectId: "agent-1",
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "ssh-dev",
				interactionSessionId: "interaction-1",
			},
		};
		const { answer, replies } = harness({
			usage,
			registry,
			agentForSession: () => chat,
		});
		await answer(read);
		expect(usage).not.toHaveBeenCalled();
		expect(registry).toHaveBeenCalledExactlyOnceWith("ssh-dev", "claude", true);
		expect(replies[0].accounts?.map(({ accountId }) => accountId)).toEqual([
			null,
			"claude-work",
		]);
	});

	it("uses only the SSH backend's logins and usage for a folderless Terminal", async () => {
		const usage = vi.fn(async () => {
			throw new Error("not this computer's");
		});
		const registry = vi.fn(async () => registryOf(null, [ranOn("claude-work")]));
		const { answer, replies } = harness({
			usage,
			registry,
			agentForSession: () => ({
				...remoteAgent("ssh-dev"),
				projectId: "agent-remote",
			}),
		});
		await answer(read);
		expect(usage).not.toHaveBeenCalled();
		expect(registry).toHaveBeenCalledExactlyOnceWith("ssh-dev", "claude", true);
		expect(replies[0].accounts?.map(({ accountId }) => accountId)).toEqual([
			null,
			"claude-work",
		]);
	});

	it("switches a remote backend's session only to a login that backend registered", async () => {
		const registry = vi.fn(async () => registryOf(null, [ranOn("claude-work")]));
		const switchAccount = vi.fn(
			async (): Promise<AgentCredentialTransitionResult> => ({
				kind: "completed",
				conversationId: "conv-1",
			}),
		);
		const remote = remoteAgent("remote-box");
		const { answer, replies } = harness({
			registry,
			switchAccount,
			agentForSession: () => remote,
			agentById: () => remote,
		});
		await answer(press("acct-spare"));
		expect(replies[0]).toMatchObject({
			outcome: "refused",
			code: "account_missing",
		});
		await answer(press("claude-work", "press-2"));
		expect(registry).toHaveBeenCalledWith("remote-box", "claude", false);
		expect(switchAccount).toHaveBeenCalledExactlyOnceWith(
			{ agentId: "agent-remote", backendProfileId: "remote-box" },
			"claude-work",
		);
	});

	it("marks none when no backend hosts the session or it does not say", async () => {
		const registry = vi.fn(async () => registryOf(null));
		const direct = harness({
			registry,
			agentForSession: () => remoteAgent(undefined),
		});
		await direct.answer(read);
		expect(registry).not.toHaveBeenCalled();
		const older = harness({ registry });
		await older.answer(read);
		expect(registry).toHaveBeenCalledTimes(1);
		for (const reply of [...direct.replies, ...older.replies]) {
			expect(reply.outcome).toBe("listed");
			for (const choice of reply.accounts) {
				expect(choice).not.toHaveProperty("agentRan");
			}
		}
	});

	/** A backend still starting or recovering can take longer than the hub
	 * listens; the phone then gets the accounts without the marks rather
	 * than no answer. */
	it("answers inside the hub's deadline when the backend is slow to say", async () => {
		const { answer, replies } = harness({
			registry: () => new Promise(() => {}),
		});
		await answer({ ...read, answer_within_ms: 0 });
		expect(replies[0].outcome).toBe("listed");
		expect(replies[0].accounts).toHaveLength(3);
		expect(replies[0].accounts[1]).not.toHaveProperty("agentRan");
	});

	it("switches through the selector's transition and answers with the new state", async () => {
		const switchAccount = vi.fn(
			async (): Promise<AgentCredentialTransitionResult> => ({
				kind: "completed",
				conversationId: "conv-1",
			}),
		);
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-spare"));
		expect(switchAccount).toHaveBeenCalledWith({ agentId: "agent-1", backendProfileId: "local" }, "acct-spare");
		expect(replies[0].outcome).toBe("switched");
		expect(replies[0].sessionId).toBe("hmux-1");
	});

	it("reports a switch queued behind a running turn as scheduled", async () => {
		const { answer, replies } = harness({
			switchAccount: async () => ({
				kind: "scheduled",
				conversationId: "conv-1",
			}),
		});
		await answer(press(null));
		expect(replies[0].outcome).toBe("scheduled");
		expect(replies[0].sessionId).toBe("hmux-1");
	});

	it("hands a retry of the same press the switch already taken", async () => {
		const switchAccount = vi.fn(
			async (): Promise<AgentCredentialTransitionResult> => ({
				kind: "completed",
				conversationId: "conv-1",
			}),
		);
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-spare"));
		await answer(press("acct-spare"));
		expect(switchAccount).toHaveBeenCalledTimes(1);
		expect(replies.map((reply) => reply.outcome)).toEqual([
			"switched",
			"switched",
		]);
	});

	/** The hub listens for less than the restart takes, so the answer comes
	 * from this side, inside the deadline the question carried. */
	it("says in_progress rather than failing when the restart outlasts the hub's deadline", async () => {
		let finish: (value: AgentCredentialTransitionResult) => void = () => {};
		const switchAccount = vi.fn(
			() =>
				new Promise<AgentCredentialTransitionResult>((resolve) => {
					finish = resolve;
				}),
		);
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-spare", "press-1", 0));
		expect(replies[0]).toMatchObject({
			outcome: "in_progress",
			sessionId: "hmux-1",
			code: "still_switching",
		});
		finish({ kind: "completed", conversationId: "conv-1" });
		await answer(press("acct-spare"));
		expect(switchAccount).toHaveBeenCalledTimes(1);
		expect(replies[1].outcome).toBe("switched");
	});

	it("says a switch the backend already admitted is still running, with what it waits on (#2662)", async () => {
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Spare",
			pending: t("agents.accountPending.loginExposed"),
		});
		const switchAccount = vi.fn(async () => {
			throw new AccountSwitchFailure("account_switch_under_way", sentence);
		});
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-spare", "press-1"));
		expect(replies[0]).toMatchObject({
			outcome: "in_progress",
			code: "still_switching",
			detail: sentence,
		});
		// The phone's retry of that press is the same switch, not a second one.
		await answer(press("acct-spare", "press-1"));
		expect(switchAccount).toHaveBeenCalledOnce();
		expect(replies[1]).toMatchObject({ outcome: "in_progress" });
	});

	it("says a switch past its first stage is still running, and one Dure couldn't learn of in time in its own words, keeping the press (#2662)", async () => {
		const finishing = t("agents.accountSwitch.underWay", {
			account: "Spare",
			pending: t("agents.changeUnderWay.keepsTrying"),
		});
		const unsure = t("agents.accountSwitch.unconfirmed", { account: "Spare" });
		const switchAccount = vi
			.fn()
			.mockRejectedValueOnce(
				new AccountSwitchFailure("account_switch_finishing", finishing),
			)
			.mockRejectedValueOnce(
				new AccountSwitchFailure("account_switch_unconfirmed", unsure),
			);
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-spare", "press-1"));
		expect(replies[0]).toMatchObject({
			outcome: "in_progress",
			code: "still_switching",
			detail: finishing,
		});
		await answer(press("acct-spare", "press-2"));
		expect(replies[1]).toMatchObject({
			outcome: "in_progress",
			code: "still_switching",
			detail: unsure,
		});
		// Its retry is that same switch, never a second one.
		await answer(press("acct-spare", "press-2"));
		expect(switchAccount).toHaveBeenCalledTimes(2);
	});

	it("refuses an account outside the provider's pool", async () => {
		const switchAccount = vi.fn();
		const { answer, replies } = harness({ switchAccount });
		await answer(press("acct-unknown", "press-a"));
		expect(replies.map((reply) => reply.code)).toEqual(["account_missing"]);
		expect(switchAccount).not.toHaveBeenCalled();
	});

	// The phone's way back from a switch that waits (#3902): it names the
	// account the session runs on.
	describe("a press on the account in use", () => {
		/** The agent with a switch to Spare that its backend keeps for its rest. */
		const waiting = (cause?: string) =>
			({
				...agent(),
				atRest: {
					changeId: "change-1",
					askedRevision: 7,
					choice: { account: { id: "acct-spare" } },
					askedAtMs: 1,
					deadlineMs: 2,
					...(cause !== undefined && { cause }),
				},
			}) as Agent;

		/** A session that starts as `first` and is whatever `keepAccount` leaves. */
		function staying(
			first: Agent,
			keep: (set: (next: Agent) => void) => Promise<boolean>,
			switching: () => boolean = () => false,
		) {
			let now = first;
			const switchAccount = vi.fn();
			const keepAccount = vi.fn(() =>
				keep((next) => {
					now = next;
				}),
			);
			return {
				...harness({
					agentForSession: () => now,
					agentById: () => now,
					switchAccount,
					keepAccount,
					switching,
				}),
				switchAccount,
				keepAccount,
			};
		}
		const takenBack = async (set: (next: Agent) => void) => {
			set(agent());
			return true;
		};

		it("takes the waiting switch back and switches nothing", async () => {
			const { answer, replies, keepAccount, switchAccount } = staying(
				waiting(),
				takenBack,
			);
			await answer(read);
			expect(
				replies[0].accounts.map((choice) => [choice.accountId, choice.pending]),
			).toEqual([
				[null, false],
				["acct-work", false],
				["acct-spare", true],
			]);
			await answer(press("acct-work"));
			expect(keepAccount).toHaveBeenCalledWith({ agentId: "agent-1", backendProfileId: "local" });
			expect(switchAccount).not.toHaveBeenCalled();
			// The session is on the account the phone named, and nothing waits.
			expect(replies[1].outcome).toBe("switched");
			expect(replies[1].accounts.some((choice) => choice.pending)).toBe(false);
		});

		it("answers the same, and asks the backend for nothing, when no switch waits", async () => {
			for (const first of [agent(), waiting("deadline")]) {
				const { answer, replies, keepAccount, switchAccount } = staying(
					first,
					takenBack,
				);
				await answer(press("acct-work"));
				expect(replies[0].outcome).toBe("switched");
				// A change that ended keeps its cause on this computer.
				expect(keepAccount).not.toHaveBeenCalled();
				expect(switchAccount).not.toHaveBeenCalled();
			}
		});

		it("says a switch this computer is making or changing is still running", async () => {
			// This window is sending a request for the agent: nothing is taken out.
			const busy = staying(waiting(), async () => false);
			await busy.answer(press("acct-work"));
			// The switch was made before it could be taken back.
			const made = staying(waiting(), async (set) => {
				set(agent("acct-spare"));
				return false;
			});
			await made.answer(press("acct-work"));
			for (const { replies, switchAccount } of [busy, made]) {
				expect(replies[0]).toMatchObject({
					outcome: "in_progress",
					code: "still_switching",
				});
				// Staying restarts nothing, so it never becomes a switch back.
				expect(switchAccount).not.toHaveBeenCalled();
			}
		});

		// A switch this window is making may be past its stop: taking its
		// intent back then would say "stayed" just before the session moves.
		it("takes nothing back while this computer is making a switch for the agent", async () => {
			const { answer, replies, keepAccount } = staying(
				waiting(),
				takenBack,
				() => true,
			);
			await answer(press("acct-work"));
			expect(keepAccount).not.toHaveBeenCalled();
			expect(replies[0]).toMatchObject({
				outcome: "in_progress",
				code: "still_switching",
			});
		});

		// Unlike a switch, nothing goes on running for a stay that was not made.
		it("tries again when the press that was told to wait is pressed again", async () => {
			let free = false;
			const { answer, replies, keepAccount } = staying(waiting(), async (set) => {
				if (free) set(agent());
				return free;
			});
			await answer(press("acct-work", "press-stay"));
			free = true;
			await answer(press("acct-work", "press-stay"));
			expect(keepAccount).toHaveBeenCalledTimes(2);
			expect(replies.map((reply) => reply.outcome)).toEqual([
				"in_progress",
				"switched",
			]);
		});

		// The switch gave the agent a new session, so the one the phone named
		// is gone. The press is confirmed like every press: were it found, it
		// would be a switch back that nobody was asked about.
		it("answers a Cancel that arrives after the switch was made as a session that is gone", async () => {
			const switchAccount = vi.fn();
			const keepAccount = vi.fn(async () => true);
			const { answer, replies } = harness({
				agentForSession: () => undefined,
				switchAccount,
				keepAccount,
			});
			await answer(press("acct-work"));
			expect(replies[0]).toMatchObject({
				outcome: "refused",
				code: "session_missing",
			});
			expect(switchAccount).not.toHaveBeenCalled();
			expect(keepAccount).not.toHaveBeenCalled();
		});

		it("says why the computer could not take it back", async () => {
			const { answer, replies } = staying(waiting(), async () => {
				throw new Error("agent_runtime_transition_conflict");
			});
			await answer(press("acct-work"));
			expect(replies[0]).toMatchObject({ outcome: "refused", code: "failed" });
		});

		it("hands a retry of the same press the answer already given", async () => {
			const { answer, replies, keepAccount } = staying(waiting(), takenBack);
			await answer(press("acct-work", "press-stay"));
			await answer(press("acct-work", "press-stay"));
			expect(keepAccount).toHaveBeenCalledTimes(1);
			expect(replies.map((reply) => reply.outcome)).toEqual([
				"switched",
				"switched",
			]);
		});
	});

	it("takes a press on the default as a real switch for an agent on a login no account lists (#3901)", async () => {
		const switchAccount = vi.fn(
			async (): Promise<AgentCredentialTransitionResult> => ({
				kind: "completed",
				conversationId: "conv-1",
			}),
		);
		// Unknown is not the default: the sheet marks no row for it.
		const unlisted = agent("claude-team");
		const { answer, replies } = harness({
			switchAccount,
			agentForSession: () => unlisted,
			agentById: () => unlisted,
		});
		await answer(read);
		expect(replies[0].accounts?.filter((choice) => choice.current)).toEqual([]);
		await answer(press(null));
		expect(switchAccount).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-1", backendProfileId: "local" }, null);
		expect(replies[1].outcome).toBe("switched");
	});

	it("does the same for a server's login its backend's registry does not list (#3901)", async () => {
		const registry = vi.fn(async () => registryOf(null, [ranOn("claude-work")]));
		const switchAccount = vi.fn(
			async (): Promise<AgentCredentialTransitionResult> => ({
				kind: "completed",
				conversationId: "conv-1",
			}),
		);
		// On "acct-work", which that backend did not register.
		const remote = remoteAgent("remote-box");
		const { answer, replies } = harness({
			registry,
			switchAccount,
			agentForSession: () => remote,
			agentById: () => remote,
		});
		await answer(read);
		expect(replies[0].accounts?.filter((choice) => choice.current)).toEqual([]);
		await answer(press(null));
		expect(switchAccount).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-remote", backendProfileId: "remote-box" }, null);
	});

	it("refuses a session this computer does not hold", async () => {
		const { answer, replies } = harness();
		await answer({ ...read, session_id: "hmux-gone" });
		expect(replies[0]).toMatchObject({
			outcome: "refused",
			code: "session_missing",
		});
	});

	it("keeps busy apart from failure, and never interrupts", async () => {
		const busy = new DureAgentRuntimeSourceActiveError(
			new DureBackendRequestError("agent_runtime_source_active", "busy", {
				kind: "authority_changed",
			}),
		);
		const { answer, replies } = harness({
			switchAccount: async () => {
				throw busy;
			},
		});
		await answer(press("acct-spare", "press-busy"));
		const failing = harness({
			switchAccount: async () => {
				throw new Error("agent_runtime_provider_conversation_unavailable");
			},
		});
		await failing.answer(press("acct-spare", "press-fail"));
		expect(replies[0]).toMatchObject({ outcome: "refused", code: "busy" });
		expect(failing.replies[0]).toMatchObject({
			outcome: "refused",
			code: "failed",
		});
	});

	it("sends the person to the computer for an agreement the sheet can't take", async () => {
		const refusing = async (error: Error) => {
			const { answer, replies } = harness({
				switchAccount: async () => {
					throw error;
				},
			});
			await answer(press("acct-spare"));
			return replies[0];
		};
		expect(await refusing(sharingNotAgreed())).toMatchObject({
			outcome: "refused",
			detail: t("sessions.hubAccountSwitch.needsComputer"),
		});
		// A session Dure is still bringing back is said whole, with no "Could
		// not switch" before it, and asks for a new press (#2662).
		const recovering = t("agents.accountSwitch.recovering", {
			account: "Spare",
		});
		const answered = await refusing(
			new AccountSwitchFailure("account_switch_session_recovering", recovering),
		);
		expect(answered).toMatchObject({ outcome: "refused", code: "failed" });
		expect(answered.detail).toBe(recovering);
		// Whatever else went wrong, the phone says it as the desktop does: also
		// that the agent has stopped.
		for (const sentence of [
			t("agents.accountSwitch.unchanged", {
				reason: t("agents.accountSharing.failed.inUse"),
			}),
			t("agents.accountSwitch.stopped", {
				reason: t("agents.accountSharing.failed.inUse"),
			}),
		]) {
			expect(
				await refusing(
					new AccountSwitchFailure("agent_runtime_repair_required", sentence),
				),
			).toMatchObject({
				outcome: "refused",
				detail: t("sessions.hubAccountSwitch.failed", { error: sentence }),
			});
		}
	});

	it("preserves a keep refusal on the phone without requiring a project set", async () => {
		const { answer, replies } = harness({
			switchAccount: async () => {
				throw Object.assign(new Error("Work is kept for notes."), {
					code: "project_accounts_not_allowed",
					details: { account: "Work", keptFor: ["notes"] },
				});
			},
		});
		await answer(read);
		await answer(press("acct-spare", "press-kept"));
		expect(replies[1]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_not_allowed",
			detail: "Work is kept for notes.",
		});
	});

	it.each([
		["has no set", false, []],
		["has the account in its set", true, ["acct-work", "acct-spare"]],
		["has a set without the account", true, ["acct-work"]],
	])("marks an account kept for others, without a confirmation, when the project %s", async (_name, restricted, allowed) => {
		const { answer, replies } = harness({
			projects: () => [
				{ id: "project-1", name: "cedar", path: "/work/cedar", kind: "local" } as Project,
			],
			projectAccounts: async () => ({
				projectId: "project-1",
				restricted,
				accounts: allowed.map((accountId) => ({ providerId: "claude", accountId })),
				outsideAgents: [],
				keptLogins: ["acct-spare", "acct-work"].map((accountId) => ({ providerId: "claude", accountId })),
			}),
			authorizeManualMove: async (_backend, _agent, _target, run) =>
				run({ kind: "local_permit", token: "never" }),
		});
		await answer(read);
		const spare = replies[0].accounts.find((choice) => choice.accountId === "acct-spare");
		expect(spare?.outsideProject).toBe("cedar");
		expect(spare?.outsideProjectConfirm).toBeUndefined();
		const own = replies[0].accounts.find((choice) => choice.current);
		expect(own).toMatchObject({ accountId: "acct-work" });
		expect(own?.outsideProject).toBeUndefined();
	});

	it.each([["moves to another project", "project-2"], ["is gone", null]])(
		"refuses a confirmed switch when the agent %s while the set is read again",
		async (_name, projectId) => {
			let now: Agent | undefined = agent();
			let reads = 0;
			const authorizeManualMove = vi.fn();
			const switchAccount = vi.fn();
			const { answer, replies } = harness({
				agentForSession: () => now,
				agentById: () => now,
				projects: () => [
					{ id: "project-1", name: "cedar", path: "/work/cedar", kind: "local" } as Project,
				],
				projectAccounts: async () => {
					reads += 1;
					if (reads === 2) now = projectId ? { ...agent(), projectId } : undefined;
					return {
						projectId: "project-1",
						restricted: true,
						accounts: [{ providerId: "claude", accountId: "acct-work" }],
						outsideAgents: [],
						updatedAtMs: 1,
					};
				},
				authorizeManualMove,
				switchAccount,
			});
			await answer(read);
			const confirm = replies[0].accounts.find(
				(choice) => choice.accountId === "acct-spare",
			)!.outsideProjectConfirm!;
			await answer({
				...read,
				switch: {
					action_id: "press-moved",
					account_id: "acct-spare",
					confirm_outside_project: {
						agent_id: confirm.agentId,
						project_id: confirm.projectId,
						project_name: confirm.projectName,
						set_tag: confirm.setTag,
					},
				},
			});
			expect(replies[1]).toMatchObject({
				outcome: "refused",
				code: "project_accounts_not_allowed",
			});
			expect(authorizeManualMove).not.toHaveBeenCalled();
			expect(switchAccount).not.toHaveBeenCalled();
		},
	);

	it("marks choices outside the project's allowed accounts and uses dedicated refusal codes (#4643)", async () => {
		const { answer, replies } = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => ({
				schemaVersion: 1,
				projectId: "project-1",
				restricted: true,
				accounts: [{ providerId: "claude", accountId: "acct-work" }],
				outsideAgents: [],
			}),
			switchAccount: async () => {
				const err = new Error("project_accounts_not_allowed");
				(err as Error & { code?: string }).code =
					"project_accounts_not_allowed";
				throw err;
			},
		});
		await answer(read);
		expect(
			replies[0].accounts.map((choice) => [
				choice.accountId,
				choice.outsideProject ?? null,
			]),
		).toEqual([
			[null, "Client Portal"],
			["acct-work", null],
			["acct-spare", "Client Portal"],
		]);

		await answer(press("acct-spare", "press-outside"));
		expect(replies[1]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_not_allowed",
			detail: t("sessions.hubAccountSwitch.projectAccountsNotAllowed", {
				project: "Client Portal",
			}),
		});

		const unreadable = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => {
				const err = new Error("project_accounts_unreadable");
				(err as Error & { code?: string }).code =
					"project_accounts_unreadable";
				throw err;
			},
			switchAccount: async () => {
				const err = new Error("project_accounts_unreadable");
				(err as Error & { code?: string }).code =
					"project_accounts_unreadable";
				throw err;
			},
		});
		// An unreadable record marks no account as outside the set on read;
		// pressing one is refused with project_accounts_unreadable.
		await unreadable.answer(read);
		expect(
			unreadable.replies[0].accounts.every(
				(choice) => choice.outsideProject === undefined,
			),
		).toBe(true);
		await unreadable.answer(press("acct-spare", "press-unreadable"));
		expect(unreadable.replies[1]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_unreadable",
			detail: t("sessions.hubAccountSwitch.projectAccountsUnreadable", {
				project: "Client Portal",
			}),
		});
	});

	it("Step B: confirms outside-project switches via main-window permit, refuses stale sets, and never replaces another app's key (#4643)", async () => {
		let currentAccounts = [{ providerId: "claude", accountId: "acct-work" }];
		let updatedAtMs = 1000;
		const authorized: unknown[] = [];
		const overridesSeen: unknown[] = [];
		const { answer, replies } = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => ({
				projectId: "project-1",
				restricted: true,
				accounts: currentAccounts,
				outsideAgents: [],
				updatedAtMs,
			}),
			authorizeManualMove: async (backendProfileId, agentId, target, run) => {
				authorized.push({ backendProfileId, agentId, target });
				return run({ kind: "local_permit", token: "permit-once-1" });
			},
			switchAccount: async (_agentId, _target, override) => {
				overridesSeen.push(override);
				return { kind: "completed", conversationId: "conv-1" };
			},
		});

		await answer(read);
		const spareChoice = replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		);
		expect(spareChoice?.outsideProject).toBe("Client Portal");
		expect(spareChoice?.outsideProjectConfirm).toMatchObject({
			agentId: "agent-1",
			projectId: "project-1",
			projectName: "Client Portal",
		});
		const confirm = spareChoice!.outsideProjectConfirm!;

		// Confirming with the exact agent, project, and set mints a one-time permit and switches.
		await answer({
			request_id: "req-confirm-ok",
			session_id: "hmux-1",
			answer_within_ms: HUB_DEADLINE_MS,
			switch: {
				action_id: "press-confirm-ok",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: confirm.agentId,
					project_id: confirm.projectId,
					project_name: confirm.projectName,
					set_tag: confirm.setTag,
				},
			},
		});
		expect(replies[1].outcome).toBe("switched");
		expect(authorized).toEqual([
			{
				backendProfileId: "local",
				agentId: "agent-1",
				target: {
					kind: "account",
					providerId: "claude",
					accountId: "acct-spare",
				},
			},
		]);
		expect(overridesSeen).toEqual([
			{ kind: "local_permit", token: "permit-once-1" },
		]);

		// If the project's set changed since the phone read the list, refuse with
		// Step A's code without minting a permit or calling switchAccount.
		updatedAtMs = 2000;
		currentAccounts = [
			{ providerId: "claude", accountId: "acct-work" },
			{ providerId: "claude", accountId: "acct-other" },
		];
		await answer({
			request_id: "req-confirm-stale",
			session_id: "hmux-1",
			answer_within_ms: HUB_DEADLINE_MS,
			switch: {
				action_id: "press-confirm-stale",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: confirm.agentId,
					project_id: confirm.projectId,
					project_name: confirm.projectName,
					set_tag: confirm.setTag,
				},
			},
		});
		expect(replies[2]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_not_allowed",
		});
		expect(authorized).toHaveLength(1);

		// A project name with leading/trailing spaces is trimmed on both list and
		// confirm sides so it matches rather than refusing forever (#4643).
		const padded = harness({
			projects: () => [
				{
					id: "project-1",
					name: "  Client Portal  ",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => ({
				projectId: "project-1",
				restricted: true,
				accounts: [{ providerId: "claude", accountId: "acct-work" }],
				outsideAgents: [],
				updatedAtMs: 1000,
			}),
			authorizeManualMove: async (_backendProfileId, _agentId, _target, run) =>
				run({ kind: "local_permit", token: "permit-padded" }),
		});
		await padded.answer(read);
		const paddedConfirm = padded.replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		)!.outsideProjectConfirm!;
		expect(paddedConfirm.projectName).toBe("Client Portal");
		await padded.answer({
			request_id: "req-padded",
			answer_within_ms: HUB_DEADLINE_MS,
			session_id: "hmux-1",
			switch: {
				action_id: "press-padded",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: paddedConfirm.agentId,
					project_id: paddedConfirm.projectId,
					project_name: paddedConfirm.projectName,
					set_tag: paddedConfirm.setTag,
				},
			},
		});
		expect(padded.replies[1].outcome).toBe("switched");

		// A remote server that goes by another computer's key is never replaced
		// from the phone: returns project_accounts_other_app with Step A's copy.
		const otherApp = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => ({
				projectId: "project-1",
				restricted: true,
				accounts: [{ providerId: "claude", accountId: "acct-work" }],
				outsideAgents: [],
				updatedAtMs: 1000,
			}),
			authorizeManualMove: async () => {
				const err = new Error("project_accounts_other_app");
				(err as Error & { code?: string }).code = "project_accounts_other_app";
				throw err;
			},
		});
		await otherApp.answer(read);
		const otherConfirm = otherApp.replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		)!.outsideProjectConfirm!;
		await otherApp.answer({
			request_id: "req-other-app",
			session_id: "hmux-1",
			answer_within_ms: HUB_DEADLINE_MS,
			switch: {
				action_id: "press-other-app",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: otherConfirm.agentId,
					project_id: otherConfirm.projectId,
					project_name: otherConfirm.projectName,
					set_tag: otherConfirm.setTag,
				},
			},
		});
		expect(otherApp.replies[1]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_other_app",
			detail: t("sessions.hubAccountSwitch.projectAccountsNotAllowed", {
				project: "Client Portal",
			}),
		});
	});

	it("Step B: remembers a confirmed press before re-reading the set so concurrent retries mint only one permit, and forgets it when the read refuses (#4643)", async () => {
		let resolveRead:
			| ((
					value: {
						projectId: string;
						restricted: boolean;
						accounts: { providerId: string; accountId: string }[];
						outsideAgents: never[];
						updatedAtMs: number;
					},
			  ) => void)
			| undefined;
		let readCount = 0;
		let authorizeCount = 0;
		const { answer, replies } = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: () => {
				readCount += 1;
				if (readCount !== 2) {
					return Promise.resolve({
						projectId: "project-1",
						restricted: true,
						accounts: [{ providerId: "claude", accountId: "acct-work" }],
						outsideAgents: [],
						updatedAtMs: 1000,
					});
				}
				return new Promise((resolve) => {
					resolveRead = resolve;
				});
			},
			authorizeManualMove: async (_backendProfileId, _agentId, _target, run) => {
				authorizeCount += 1;
				return run({ kind: "local_permit", token: `permit-${authorizeCount}` });
			},
		});

		await answer(read);
		const confirm = replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		)!.outsideProjectConfirm!;
		const dispatch: HubSessionAccountDispatch = {
			request_id: "req-dup-1",
			answer_within_ms: HUB_DEADLINE_MS,
			session_id: "hmux-1",
			switch: {
				action_id: "press-dup",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: confirm.agentId,
					project_id: confirm.projectId,
					project_name: confirm.projectName,
					set_tag: confirm.setTag,
				},
			},
		};

		// Two identical presses arrive while projectAccounts is still in flight.
		const first = answer(dispatch);
		const second = answer({ ...dispatch, request_id: "req-dup-2" });
		await Promise.resolve();
		expect(readCount).toBe(2);
		resolveRead!({
			projectId: "project-1",
			restricted: true,
			accounts: [{ providerId: "claude", accountId: "acct-work" }],
			outsideAgents: [],
			updatedAtMs: 1000,
		});
		await Promise.all([first, second]);
		expect(authorizeCount).toBe(1);
		expect(replies[1].outcome).toBe("switched");
		expect(replies[2].outcome).toBe("switched");

		// When the set re-read refuses before any permit is minted, the press is
		// forgotten so a subsequent retry is not stuck on a cached refusal.
		let failReads = true;
		let retryReads = 0;
		const forgotten = harness({
			projects: () => [
				{
					id: "project-1",
					name: "Client Portal",
					path: "/work/client",
					kind: "local",
				} as Project,
			],
			projectAccounts: async () => {
				retryReads += 1;
				if (retryReads === 1) {
					return {
						projectId: "project-1",
						restricted: true,
						accounts: [{ providerId: "claude", accountId: "acct-work" }],
						outsideAgents: [],
						updatedAtMs: 1000,
					};
				}
				if (failReads) {
					const err = new Error("project_accounts_unreadable");
					(err as Error & { code?: string }).code =
						"project_accounts_unreadable";
					throw err;
				}
				return {
					projectId: "project-1",
					restricted: true,
					accounts: [{ providerId: "claude", accountId: "acct-work" }],
					outsideAgents: [],
					updatedAtMs: 1000,
				};
			},
			authorizeManualMove: async (_backendProfileId, _agentId, _target, run) =>
				run({ kind: "local_permit", token: "permit-after-forget" }),
		});
		await forgotten.answer(read);
		const fConfirm = forgotten.replies[0].accounts.find(
			(choice) => choice.accountId === "acct-spare",
		)!.outsideProjectConfirm!;
		const fDispatch: HubSessionAccountDispatch = {
			request_id: "req-forget-1",
			answer_within_ms: HUB_DEADLINE_MS,
			session_id: "hmux-1",
			switch: {
				action_id: "press-forget",
				account_id: "acct-spare",
				confirm_outside_project: {
					agent_id: fConfirm.agentId,
					project_id: fConfirm.projectId,
					project_name: fConfirm.projectName,
					set_tag: fConfirm.setTag,
				},
			},
		};
		await forgotten.answer(fDispatch);
		expect(forgotten.replies[1]).toMatchObject({
			outcome: "refused",
			code: "project_accounts_unreadable",
		});
		failReads = false;
		await forgotten.answer({ ...fDispatch, request_id: "req-forget-2" });
		expect(forgotten.replies[2].outcome).toBe("switched");
	});
});
