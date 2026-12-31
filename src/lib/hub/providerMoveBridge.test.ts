import { describe, expect, it, vi } from "vitest";
import { AccountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { AccountProfile, Agent, Project } from "@/types";
import { type AgentOnItsBackend, createHubProviderMoveAnswerer, moveGoesOn, type ProviderMovePorts } from "./providerMoveBridge";
import type { HubProviderMoveReply, ProviderMovePress } from "./providerMoveWire";

const accounts = [
	{ id: "claude-work", provider: "claude", name: "Work", dir: "/profiles/work" },
	{ id: "codex-work", provider: "codex", name: "Work", dir: "/profiles/codex-work" },
	{ id: "codex-spare", provider: "codex", name: "Spare", dir: "/profiles/codex-spare" },
] as AccountProfile[];

const agentOn = (provider: string, sessionId: string) =>
	({
		id: "agent-1",
		provider,
		projectId: "project-1",
		runtimeBinding: { schemaVersion: 1, runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId, workspaceId: "ws-1" },
	}) as Agent;

const waitingMove = (changeId: string, extra: object = {}) =>
	({ changeId, choice: { moveTo: { providerId: "codex", account: { id: "codex-work" } } }, ...extra }) as unknown as AgentRuntimeAtRestV1;

function harness(overrides: Partial<ProviderMovePorts> = {}) {
	const state = {
		agent: agentOn("claude", "session-1"),
		on: { provider: "claude", permissionMode: "default" } as AgentOnItsBackend,
	};
	const move = vi.fn(async () => {
		state.agent = agentOn("codex", "session-2");
		state.on = { provider: "codex", permissionMode: "default" };
		return { kind: "completed" as const, conversationId: null };
	});
	const cancel = vi.fn(async () => {
		state.on = { ...state.on, atRest: undefined };
	});
	const replies: HubProviderMoveReply[] = [];
	const sessionIdOf = (agent: Agent) => agent.runtimeBinding?.sessionId;
	const answer = createHubProviderMoveAnswerer({
		agentForSession: (id) => (sessionIdOf(state.agent) === id ? state.agent : undefined),
		agentById: ({ agentId }) => (agentId === state.agent.id ? state.agent : undefined),
		sessionIdOf,
		accounts: () => accounts,
		projects: () => [{ id: "project-1", name: "cedar", path: "/work/app", kind: "local" }] as Project[],
		usage: async () => {
			throw new Error("usage is advisory");
		},
		registry: async () => ({ profiles: [], policy: null, agentRan: null, logins: null, defaultProviderIdentity: "openai:person" }),
		target: (agent) => (agent.provider === "claude" ? "codex" : "claude"),
		inspect: async () => state.on,
		after: () => "waits_for_message",
		move,
		cancel,
		report: async (_id, reply) => replies.push(reply),
		...overrides,
	});
	const ask = async (press?: ProviderMovePress, session_id = "session-1") => {
		await answer({ request_id: "provider-move-1", answer_within_ms: 16_000, session_id, ...(press && { press }) });
		return replies[replies.length - 1];
	};
	return { ask, state, move, cancel };
}

const goOn = (action_id = "press-1", account_id: string | null = "codex-work"): ProviderMovePress => ({
	action_id,
	agent_id: "agent-1",
	wish: { kind: "move", from_provider: "claude", to_provider: "codex", account_id },
});
const cancelOf = (change_id: string): ProviderMovePress => ({
	action_id: "cancel-1",
	agent_id: "agent-1",
	wish: { kind: "cancel", change_id },
});

describe("a phone lets an agent go on with another provider", () => {
	it.each([true, false])("targets only the named session for Cancel, move and retry (local first: %s)", async (first) => {
		const other = agentOn("claude", "other");
		if (other.runtimeBinding?.runtime === "hmux_managed_v1")
			other.runtimeBinding = { ...other.runtimeBinding, backendProfileId: "other-backend" };
		const owner = { agentId: "agent-1", backendProfileId: "local" };
		const seen: Agent[] = [];
		const { state, ask, cancel, move } = harness({
			agentForSession: (id) => agents().find((one) => one.runtimeBinding?.sessionId === id),
			agentById: ({ agentId, backendProfileId }) => {
				const found = resolveBackendAgentTarget(agents(), [], agentId, backendProfileId);
				return found.kind === "match" ? found.agent : undefined;
			},
			inspect: async (agent) => { seen.push(agent); return state.on; },
		});
		function agents(): Agent[] { return first ? [state.agent, other] : [other, state.agent]; }
		state.on = { ...state.on, atRest: waitingMove("pending") };
		expect(await ask()).toMatchObject({ outcome: "listed", session_id: "session-1" });
		expect(await ask(cancelOf("pending"))).toMatchObject({ outcome: "cancelled" });
		expect(await ask(goOn())).toMatchObject({ outcome: "moved", session_id: "session-2" });
		expect(await ask(goOn())).toMatchObject({ outcome: "moved", session_id: "session-2" });
		expect(await ask(goOn("late"))).toMatchObject({ outcome: "refused", code: "session_missing" });
		expect(await ask({ ...cancelOf("pending"), action_id: "late-cancel" })).toMatchObject({ code: "session_missing" });
		expect(seen).not.toContain(other);
		expect(cancel).toHaveBeenCalledExactlyOnceWith(owner, "pending");
		expect(move).toHaveBeenCalledExactlyOnceWith(owner, "codex", "codex-work");
	});

	it("refuses a move or Cancel whose session belongs to a different ID", async () => {
		const inspect = vi.fn(async () => ({ provider: "claude", permissionMode: "default" as const, atRest: waitingMove("pending") }));
		const { ask, move, cancel } = harness({
			agentForSession: () => ({ ...agentOn("claude", "session-1"), id: "someone-else" }), inspect,
		});
		for (const press of [goOn(), cancelOf("pending")]) {
			expect(await ask(press)).toMatchObject({ outcome: "refused", code: "session_missing" });
		}
		expect(inspect).not.toHaveBeenCalled();
		expect(move).not.toHaveBeenCalled();
		expect(cancel).not.toHaveBeenCalled();
	});

	it("lists the other provider's logins, and none that the computer would refuse or ask about as a choice", async () => {
		const { ask, move } = harness({
			projectAccounts: async () =>
				({
					projectId: "project-1",
					restricted: true,
					accounts: [{ providerId: "codex", accountId: "codex-work" }],
				}) as never,
		});
		const { offer, outcome } = await ask();
		expect(outcome).toBe("listed");
		expect(offer).toMatchObject({ agent_id: "agent-1", from_provider: "claude", to_provider: "codex", after: "waits_for_message" });
		expect(offer?.logins).toEqual([
			{ selectable: false, reason: "outside_project", outside_project: "cedar" },
			{ account_id: "codex-work", label: "Work", selectable: true },
			{ account_id: "codex-spare", label: "Spare", selectable: false, reason: "outside_project", outside_project: "cedar" },
		]);
		expect(await ask(goOn("press-1", "codex-spare"))).toMatchObject({ outcome: "refused", code: "outside_project" });
		expect(move).not.toHaveBeenCalled();
	});

	it("marks a login at its limit, a signed-out default and one in a recovery group", async () => {
		const usage = async () =>
			({
				codexLogins: [
					{ credentialId: null, usage: { signedOut: { lastSeen: "not_signed_in" } } },
					{ credentialId: "codex-work", usage: { weekly: { usedPercent: 100, resetsAtMs: Date.now() + 86_400_000, capturedAtMs: Date.now() }, capturedAtMs: Date.now() } },
				],
			}) as never;
		const { offer } = await harness({ usage }).ask();
		expect(offer?.logins[0]).toMatchObject({ selectable: false, reason: "signed_out" });
		expect(offer?.logins[1]).toMatchObject({ account_id: "codex-work", selectable: false, reason: "at_limit" });

		const profile = (providerId: string, referenceId: string) => ({ schemaVersion: 1, providerId, referenceId, credentialGeneration: `generation-${referenceId}` });
		const grouped = harness({
			registry: async (_backend, provider) =>
				({
					profiles: provider === "codex" ? [profile("codex", "codex-work"), profile("codex", "codex-spare")] : [],
					policy: provider === "codex" ? { groups: [{ name: "team", accounts: ["codex-spare"] }] } : null,
					agentRan: null,
					logins: null,
				}) as never,
		});
		const { offer: inGroup } = await grouped.ask();
		expect(inGroup?.logins.find((login) => login.account_id === "codex-spare")).toMatchObject({ selectable: false, reason: "on_computer" });
		// Nothing was read of the default login: it isn't there to choose.
		expect(inGroup?.logins.some((login) => login.account_id === undefined)).toBe(false);
	});

	it("asks to try again rather than list logins whose registry didn't answer", async () => {
		const { ask, move } = harness({
			registry: async () => {
				throw new Error("offline");
			},
		});
		expect(await ask()).toMatchObject({ outcome: "refused", code: "unread" });
		expect(await ask(goOn())).toMatchObject({ outcome: "refused", code: "unread" });
		expect(move).not.toHaveBeenCalled();
	});

	it("moves once, however often the same press arrives, and names the new session", async () => {
		const { ask, move } = harness();
		expect(await ask(goOn())).toMatchObject({ outcome: "moved", provider: "codex", session_id: "session-2" });
		expect(await ask(goOn())).toMatchObject({ outcome: "moved", session_id: "session-2" });
		expect(move).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-1", backendProfileId: "local" }, "codex", "codex-work");
	});

	it("leaves an agent alone that has moved since the person looked", async () => {
		const { ask, state, move } = harness();
		state.agent = agentOn("codex", "session-2");
		state.on = { provider: "codex", permissionMode: "default" };
		expect(await ask(goOn())).toMatchObject({ outcome: "already_elsewhere", provider: "codex", session_id: "session-2" });
		expect(move).not.toHaveBeenCalled();
	});

	it("goes by the backend where this window hasn't heard of a move yet", async () => {
		const { ask, state, move } = harness();
		state.on = { provider: "codex", permissionMode: "default" };
		const reply = await ask(goOn());
		expect(reply).toMatchObject({ outcome: "already_elsewhere", provider: "codex" });
		// The session this window knows is the one the agent left.
		expect(reply).not.toHaveProperty("session_id");
		expect(move).not.toHaveBeenCalled();
	});

	it("doesn't act on a late press after the agent went there and back", async () => {
		const { ask, state, move } = harness();
		state.agent = agentOn("claude", "session-3");
		expect(await ask(goOn())).toMatchObject({ outcome: "refused", code: "session_missing" });
		expect(move).not.toHaveBeenCalled();
	});

	it("says that an agent which began to work moves when its turn ends", async () => {
		const { ask } = harness({ move: async () => ({ kind: "scheduled", conversationId: null }) });
		expect(await ask(goOn())).toMatchObject({ outcome: "scheduled", provider: "claude", session_id: "session-1" });
	});

	it("lets a retry that arrives during the move reach that same move", async () => {
		let finish!: () => void;
		const slow = vi.fn(
			() =>
				new Promise<{ kind: "completed"; conversationId: null }>((resolve) => {
					finish = () => resolve({ kind: "completed", conversationId: null });
				}),
		);
		const { ask } = harness({ move: slow });
		const first = ask(goOn());
		await vi.waitFor(() => expect(slow).toHaveBeenCalledOnce());
		const second = ask(goOn());
		finish();
		expect((await Promise.all([first, second])).map((reply) => reply.outcome)).toEqual(["moved", "moved"]);
		expect(slow).toHaveBeenCalledOnce();
	});

	it("keeps an agent in Plan, or with another change that waits, where it is", async () => {
		const { ask, state, move } = harness();
		state.on = { provider: "claude", permissionMode: "plan" };
		expect((await ask()).offer).toMatchObject({ held: "plan", logins: [] });
		expect(await ask(goOn())).toMatchObject({ outcome: "refused", code: "plan" });
		state.on = {
			provider: "claude",
			permissionMode: "default",
			atRest: { changeId: "change-1", choice: { model: { id: "opus" } } } as unknown as AgentRuntimeAtRestV1,
		};
		expect((await ask()).offer).toMatchObject({ held: "other_change", logins: [] });
		expect(await ask(goOn("press-2"))).toMatchObject({ outcome: "refused", code: "other_change" });
		expect(move).not.toHaveBeenCalled();
	});

	it("refuses a login that its row doesn't offer", async () => {
		const { ask, move } = harness();
		expect(await ask(goOn("press-1", "codex-gone"))).toMatchObject({ outcome: "refused", code: "account_missing" });
		expect(move).not.toHaveBeenCalled();
	});

	it("takes back the very move that waits, whoever asked for it", async () => {
		const { ask, state, cancel } = harness();
		state.on = { ...state.on, atRest: waitingMove("made-on-the-computer") };
		expect((await ask()).offer?.waiting).toEqual({ change_id: "made-on-the-computer", account_id: "codex-work" });
		expect(await ask(cancelOf("made-on-the-computer"))).toMatchObject({ outcome: "cancelled", provider: "claude" });
		expect(cancel).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-1", backendProfileId: "local" }, "made-on-the-computer");
	});

	it("changes nothing by a Cancel that comes late or names another change", async () => {
		const { ask, state, cancel } = harness();
		state.on = { ...state.on, atRest: waitingMove("a-newer-one") };
		expect(await ask(cancelOf("an-older-one"))).toMatchObject({ outcome: "refused", code: "not_waiting" });
		state.agent = agentOn("codex", "session-2");
		state.on = { provider: "codex", permissionMode: "default" };
		expect(await ask({ ...cancelOf("a-newer-one"), action_id: "cancel-2" })).toMatchObject({
			outcome: "refused",
			code: "not_waiting",
			provider: "codex",
			session_id: "session-2",
		});
		expect(cancel).not.toHaveBeenCalled();
	});

	it("says why a move that waited wasn't made, with the logins to try again", async () => {
		const { ask, state } = harness();
		state.on = { ...state.on, atRest: waitingMove("change-1", { cause: "deadline_passed" }) };
		const { offer } = await ask();
		expect(offer).toMatchObject({ ended: expect.any(String), ended_code: "still_working" });
		state.on = { ...state.on, atRest: waitingMove("change-1", { cause: "a_cause_without_a_word" }) };
		expect((await ask()).offer).toMatchObject({ ended: expect.any(String), ended_code: undefined });
		expect(offer?.waiting).toBeUndefined();
		expect(offer?.logins.length).toBeGreaterThan(0);
	});

	it("names the folder question that the move waits for", async () => {
		const refusal = new DureBackendRequestError("agent_spawn_waiting_for_folder_trust", "asks", { kind: "remote" } as never, {
			operationId: "move-agent-1",
		});
		const { ask } = harness({
			move: async () => {
				throw new AccountSwitchFailure("account_move_asks_folder", "Codex asks first.", refusal);
			},
		});
		expect(await ask(goOn())).toMatchObject({ outcome: "asks_folder", folder_operation_id: "move-agent-1", provider: "claude" });
	});
});

describe("what the agent does once it moved", () => {
	it("goes on with a turn that a limit or a sign-out stopped, and with no other", () => {
		expect(moveGoesOn("limit", undefined)).toBe("goes_on");
		expect(moveGoesOn("error", "usage_limit")).toBe("goes_on");
		expect(moveGoesOn("error", "authentication_failed")).toBe("goes_on");
		expect(moveGoesOn("signedOut", "authentication_failed")).toBe("goes_on");
		expect(moveGoesOn("signedOut", undefined)).toBe("waits_for_message");
		expect(moveGoesOn("exited", undefined)).toBe("waits_for_message");
		expect(moveGoesOn("error", "provider_error")).toBe("waits_for_message");
		expect(moveGoesOn("waiting", undefined)).toBe("waits_for_message");
		expect(moveGoesOn("working", undefined)).toBe("when_turn_ends");
	});
});
