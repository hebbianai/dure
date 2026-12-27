import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type {
	Agent,
	DeferredCredentialSwitchIntentV1,
	PendingChatHandoverV1,
} from "@/types";
import {
	installSavedChangeHandOver,
	savedChangeForBackend,
} from "./agentRuntimeAtRestHandOver";

const NOW = 100 * 60 * 60_000;
const HOUR = 60 * 60_000;
const source = {
	model: "opus",
	effort: "high",
	permissionMode: "default",
} as const;
/** A switch this app saved for a backend-run agent before the update. */
const saved = (
	patch: Partial<DeferredCredentialSwitchIntentV1> = {},
): DeferredCredentialSwitchIntentV1 =>
	({
		schemaVersion: 1,
		requestId: "request-1",
		sourceCredentialId: "home",
		targetCredentialId: "work",
		sourceSelectionRevision: 7,
		requestedAtMs: NOW - HOUR,
		...patch,
	}) as DeferredCredentialSwitchIntentV1;
const move = (patch: Partial<PendingChatHandoverV1> = {}) =>
	({
		requestId: "move-1",
		requestedAtMs: NOW - HOUR,
		...patch,
	}) as PendingChatHandoverV1;

const flush = () => vi.advanceTimersByTimeAsync(0);
/** As long as the hand-over leaves a backend that gave no answer. */
const later = () => vi.advanceTimersByTimeAsync(30_000);
const current = (): Agent => useStore.getState().agents[0];

describe("what this app saved for an agent's backend before the update", () => {
	const change = (agent: Parameters<typeof savedChangeForBackend>[0]) =>
		savedChangeForBackend(agent, NOW);

	it("is nothing for an agent with nothing saved, or with the app's own switch", () => {
		expect(change({})).toBeUndefined();
		expect(
			change({
				pendingCredentialSwitch: saved({ sourceSelectionRevision: undefined }),
			}),
		).toBeUndefined();
	});

	it("is the account, with the agreement its person gave", () => {
		expect(
			change({ pendingCredentialSwitch: saved({ shareConversations: true }) }),
		).toEqual({ edit: { account: { id: "work" } }, shareConversations: true });
	});

	it("is the model and effort alone when the account stays, over what the agent runs with", () => {
		const { settings } =
			change({
				pendingCredentialSwitch: saved({
					targetCredentialId: "home",
					targetLaunchSelection: {
						model: "sonnet",
						effort: null,
						permissionMode: "skip_permissions",
					},
				}),
			})?.edit ?? {};
		if (typeof settings !== "function") throw new Error("no settings saved");
		// A permission mode can't wait: the agent keeps the one it runs with.
		expect(settings(source)).toEqual({
			model: "sonnet",
			effort: null,
			permissionMode: "default",
		});
	});

	it("is the move into Chat, with whatever else was saved", () => {
		expect(change({ pendingChatHandover: move() })).toEqual({
			edit: { chat: true },
		});
		expect(
			change({
				pendingCredentialSwitch: saved(),
				pendingChatHandover: move(),
			}),
		).toEqual({ edit: { account: { id: "work" }, chat: true } });
	});

	// The agent would restart on it long after its person asked, unasked.
	it.each([
		["had ended with an error", { lastError: "provider_login_required" }],
		["was asked for a day ago", { requestedAtMs: NOW - 24 * HOUR }],
	])("asks for no part that %s", (_, ended) => {
		expect(
			change({
				pendingCredentialSwitch: saved({ ...ended, shareConversations: true }),
				pendingChatHandover: move(),
			}),
		).toEqual({ edit: { chat: true } });
		expect(
			change({
				pendingCredentialSwitch: saved(),
				pendingChatHandover: move(ended),
			}),
		).toEqual({ edit: { account: { id: "work" } } });
		expect(change({ pendingChatHandover: move(ended) })).toEqual({ edit: {} });
	});
});

describe("handing the saved changes to each agent's backend", () => {
	let stop: (() => void) | undefined;
	const ask = vi.fn();
	/** Whether this window can tell that the agent's backend keeps changes. */
	const keeps = vi.fn();
	/** The agent's Host reports, as it does again after each change of it. */
	const hostReports = (revision = "4") =>
		useStore.setState({
			sessionAgentRuntimeState: {
				[current().sessionId]: { revision } as HmuxAgentRuntimeState,
			},
		});
	const install = () => {
		stop = installSavedChangeHandOver(ask, keeps);
	};
	const refusal = (disposition: "terminal" | "retry_same") =>
		new DureBackendRequestError("refused", "refused", {
			kind: "operation",
			disposition,
		});

	beforeEach(() => {
		vi.useFakeTimers({ now: NOW });
		ask.mockReset().mockResolvedValue({ kind: "waits" });
		keeps.mockReset().mockResolvedValue(true);
		useStore.setState({
			agents: [
				managedAgentFixture({
					pendingCredentialSwitch: saved(),
					pendingChatHandover: move(),
				}),
			],
			sessionAgentRuntimeState: {},
		});
	});
	afterEach(() => {
		stop?.();
		stop = undefined;
		vi.useRealTimers();
	});

	it("waits until the agent's Host reports, then asks its backend once and keeps nothing here", async () => {
		install();
		await flush();
		expect(ask).not.toHaveBeenCalled();

		hostReports();
		await flush();
		expect(keeps).toHaveBeenCalledExactlyOnceWith("local");
		expect(ask).toHaveBeenCalledExactlyOnceWith({
			agentId: current().id,
			backendProfileId: "local",
			edit: { account: { id: "work" }, chat: true },
		});
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();

		// Later changes of the store ask nothing again.
		hostReports("5");
		await later();
		expect(ask).toHaveBeenCalledOnce();
	});

	it.each([
		["refuses it", refusal("terminal")],
		[
			"says that the agent is busy and keeps no change",
			new DureAgentRuntimeSourceActiveError(refusal("retry_same"), 7),
		],
	])("keeps nothing here either when the backend %s", async (_, answer) => {
		ask.mockRejectedValue(answer);
		hostReports();
		install();
		await flush();
		expect(ask).toHaveBeenCalledOnce();
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();
	});

	// As after the update that restarts it too.
	it("keeps the change for a backend that gave no answer, and asks again after a while", async () => {
		ask.mockRejectedValue(new Error("backend_transport_closed"));
		hostReports();
		install();
		await flush();
		expect(ask).toHaveBeenCalledOnce();
		expect(current().pendingCredentialSwitch).toEqual(saved());
		expect(current().pendingChatHandover).toEqual(move());

		// A backend that restarts is not asked at each report of the Host.
		hostReports("5");
		hostReports("6");
		await flush();
		expect(ask).toHaveBeenCalledOnce();

		ask.mockRejectedValue(refusal("retry_same"));
		await later();
		expect(ask).toHaveBeenCalledTimes(2);
		expect(current().pendingCredentialSwitch).toEqual(saved());

		ask.mockResolvedValue({ kind: "waits" });
		await later();
		expect(ask).toHaveBeenCalledTimes(3);
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();
	});

	it("asks a backend that gives no answer a few times a run, and leaves the change for the next start", async () => {
		ask.mockRejectedValue(new Error("backend_transport_closed"));
		install();
		for (const revision of ["4", "5", "6", "7", "8"]) {
			hostReports(revision);
			await later();
		}
		expect(ask).toHaveBeenCalledTimes(3);
		expect(current().pendingCredentialSwitch).toEqual(saved());
	});

	// Its busy answer would then read as a backend that keeps no change.
	it("does not ask a backend of which it can't tell that it keeps changes, until it can", async () => {
		keeps.mockResolvedValue(false);
		ask.mockRejectedValue(
			new DureAgentRuntimeSourceActiveError(refusal("retry_same"), 7),
		);
		hostReports();
		install();
		await flush();
		expect(ask).not.toHaveBeenCalled();
		expect(current().pendingCredentialSwitch).toEqual(saved());
		expect(current().pendingChatHandover).toEqual(move());

		keeps.mockResolvedValue(true);
		ask.mockResolvedValue({ kind: "waits" });
		await later();
		expect(ask).toHaveBeenCalledOnce();
		expect(current().pendingCredentialSwitch).toBeUndefined();
	});

	// The saved one showed nowhere since the update: the later one was asked
	// for by someone who saw only that.
	it("lets a change the agent's backend already keeps stand, and deletes the saved one without asking", async () => {
		const kept = {
			changeId: "change-2",
			askedRevision: 8,
			choice: { model: { id: "sonnet" } },
			askedAtMs: NOW - 1,
			deadlineMs: NOW + 24 * HOUR,
		};
		useStore.setState((state) => ({
			agents: state.agents.map((agent) => ({ ...agent, atRest: kept })),
		}));
		hostReports();
		install();
		await flush();
		expect(ask).not.toHaveBeenCalled();
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();
		expect(current().atRest).toEqual(kept);
	});

	it("deletes a change that asks for nothing without asking, whether or not the agent's Host reports", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({
					pendingCredentialSwitch: saved({ lastError: "provider_login_required" }),
					pendingChatHandover: move({ requestedAtMs: NOW - 30 * HOUR }),
				}),
			],
		});
		install();
		await flush();
		expect(ask).not.toHaveBeenCalled();
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();
	});

	it("names the backend of the agent it asks for, so another computer's agent with the same ID keeps what it has", async () => {
		const local = current();
		const remote: Agent = {
			...managedAgentFixture({ pendingChatHandover: move() }),
			sessionId: "session-remote",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "ssh-dev",
				backendProfileId: "ssh-dev",
				sessionId: "session-remote",
				workspaceId: "workspace-remote",
				createIdempotencyKey: "create-remote-1",
				commandBridgeNonce: "nonce-remote-1",
			},
		};
		useStore.setState({
			agents: [local, remote],
			sessionAgentRuntimeState: {
				[local.sessionId]: { revision: "4" } as HmuxAgentRuntimeState,
			},
		});
		install();
		await flush();
		expect(ask).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: local.id, backendProfileId: "local" }),
		);
		const [first, second] = useStore.getState().agents;
		expect(first.pendingChatHandover).toBeUndefined();
		expect(second.pendingChatHandover).toEqual(move());
	});

	it("leaves the app's own switch where it is", async () => {
		const own = saved({ sourceSelectionRevision: undefined });
		useStore.setState({
			agents: [managedAgentFixture({ pendingCredentialSwitch: own })],
		});
		hostReports();
		install();
		await flush();
		expect(ask).not.toHaveBeenCalled();
		expect(current().pendingCredentialSwitch).toEqual(own);
	});
});
